//! awak's terminal host: a detached process (`awak pty-host`) that owns the
//! terminals of terminal workspaces (Claude's own interface), so they keep
//! running when awak quits, as tmux sessions did. awak talks to it over a
//! Unix socket in its data folder (`pty.sock`, 0600, same user only).
//!
//! The protocol: frames of a kind byte, a big-endian u32 length and the
//! payload. A request is a JSON frame (`{"op": …}`) answered by one JSON
//! frame; after `attach` the connection carries the terminal: data frames
//! both ways, size frames from the viewer, an exit frame from the host.

pub mod host;
pub mod screen;

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{anyhow, bail};
use serde_json::{Value, json};

pub const JSON: u8 = b'J';
pub const DATA: u8 = b'D';
pub const SIZE: u8 = b'S';
pub const EXIT: u8 = b'X';

/// The protocol's version: a host that speaks another hands its sessions
/// over to one that speaks this (`restart`).
pub const PROTO: u64 = 1;

pub fn socket(dir: &Path) -> PathBuf {
    dir.join("pty.sock")
}

pub fn write_frame(w: &mut impl Write, kind: u8, payload: &[u8]) -> std::io::Result<()> {
    let mut b = Vec::with_capacity(payload.len() + 5);
    b.push(kind);
    b.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    b.extend_from_slice(payload);
    w.write_all(&b)
}

pub fn read_frame(r: &mut impl Read) -> std::io::Result<(u8, Vec<u8>)> {
    let mut h = [0u8; 5];
    r.read_exact(&mut h)?;
    let n = u32::from_be_bytes([h[1], h[2], h[3], h[4]]) as usize;
    if n > 64 << 20 {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "frame too large"));
    }
    let mut p = vec![0u8; n];
    r.read_exact(&mut p)?;
    Ok((h[0], p))
}

/// A size frame's payload: columns, rows.
pub fn size_payload(cols: u16, rows: u16) -> [u8; 4] {
    let (c, r) = (cols.to_be_bytes(), rows.to_be_bytes());
    [c[0], c[1], r[0], r[1]]
}

/// The user id of the other end of a Unix socket (None: the system does not say).
pub fn peer_uid(s: &UnixStream) -> Option<u32> {
    use std::os::unix::io::AsRawFd;
    let fd = s.as_raw_fd();
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        let mut c = libc::ucred { pid: 0, uid: 0, gid: 0 };
        let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
        let r = unsafe { libc::getsockopt(fd, libc::SOL_SOCKET, libc::SO_PEERCRED, (&mut c as *mut libc::ucred).cast(), &mut len) };
        (r == 0).then_some(c.uid)
    }
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    {
        let (mut uid, mut gid) = (0, 0);
        (unsafe { libc::getpeereid(fd, &mut uid, &mut gid) } == 0).then_some(uid)
    }
}

/// Sends one file descriptor with one byte (SCM_RIGHTS).
pub fn send_fd(s: &UnixStream, fd: std::os::unix::io::RawFd) -> std::io::Result<()> {
    use std::os::unix::io::AsRawFd;
    unsafe {
        let mut byte = *b"F";
        let mut iov = libc::iovec { iov_base: byte.as_mut_ptr().cast(), iov_len: 1 };
        let space = libc::CMSG_SPACE(std::mem::size_of::<libc::c_int>() as u32) as usize;
        let mut buf = vec![0u8; space];
        let mut msg: libc::msghdr = std::mem::zeroed();
        msg.msg_iov = &mut iov;
        msg.msg_iovlen = 1;
        msg.msg_control = buf.as_mut_ptr().cast();
        msg.msg_controllen = space as _;
        let c = libc::CMSG_FIRSTHDR(&msg);
        (*c).cmsg_level = libc::SOL_SOCKET;
        (*c).cmsg_type = libc::SCM_RIGHTS;
        (*c).cmsg_len = libc::CMSG_LEN(std::mem::size_of::<libc::c_int>() as u32) as _;
        std::ptr::write_unaligned(libc::CMSG_DATA(c).cast::<libc::c_int>(), fd);
        if libc::sendmsg(s.as_raw_fd(), &msg, 0) != 1 {
            return Err(std::io::Error::last_os_error());
        }
    }
    Ok(())
}

/// Receives a descriptor sent with send_fd.
pub fn recv_fd(s: &UnixStream) -> std::io::Result<std::os::unix::io::OwnedFd> {
    use std::os::unix::io::{AsRawFd, FromRawFd};
    unsafe {
        let mut byte = [0u8];
        let mut iov = libc::iovec { iov_base: byte.as_mut_ptr().cast(), iov_len: 1 };
        let space = libc::CMSG_SPACE(std::mem::size_of::<libc::c_int>() as u32) as usize;
        let mut buf = vec![0u8; space];
        let mut msg: libc::msghdr = std::mem::zeroed();
        msg.msg_iov = &mut iov;
        msg.msg_iovlen = 1;
        msg.msg_control = buf.as_mut_ptr().cast();
        msg.msg_controllen = space as _;
        if libc::recvmsg(s.as_raw_fd(), &mut msg, 0) != 1 {
            return Err(std::io::Error::other("no descriptor"));
        }
        let c = libc::CMSG_FIRSTHDR(&msg);
        if c.is_null() || (*c).cmsg_type != libc::SCM_RIGHTS {
            return Err(std::io::Error::other("no descriptor"));
        }
        let fd = std::ptr::read_unaligned(libc::CMSG_DATA(c).cast::<libc::c_int>());
        libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
        Ok(std::os::unix::io::OwnedFd::from_raw_fd(fd))
    }
}

/// The bytes a named key sends (tmux's names), with the cursor keys as the
/// program asked for them (application mode or not).
pub fn key_bytes(name: &str, app_cursor: bool) -> Option<Vec<u8>> {
    let arrow = |c: char| if app_cursor { format!("\x1bO{c}") } else { format!("\x1b[{c}") };
    let s = match name {
        "Enter" => "\r".into(),
        "Escape" => "\x1b".into(),
        "Tab" => "\t".into(),
        "BTab" => "\x1b[Z".into(),
        "BSpace" => "\x7f".into(),
        "Space" => " ".into(),
        "Up" => arrow('A'),
        "Down" => arrow('B'),
        "Right" => arrow('C'),
        "Left" => arrow('D'),
        "Home" => "\x1b[H".into(),
        "End" => "\x1b[F".into(),
        "PageUp" | "PPage" => "\x1b[5~".into(),
        "PageDown" | "NPage" => "\x1b[6~".into(),
        "DC" | "Delete" => "\x1b[3~".into(),
        n => {
            // C-a … C-z.
            let c = n.strip_prefix("C-").filter(|c| c.len() == 1)?.chars().next()?.to_ascii_lowercase();
            if !c.is_ascii_lowercase() {
                return None;
            }
            ((c as u8 - b'a' + 1) as char).to_string()
        }
    };
    Some(s.into_bytes())
}

/// A viewer's answer to a terminal query (cursor position, device
/// attributes, colors, keyboard flags): the host answers those itself, and
/// several viewers would answer each one again.
pub fn is_reply(b: &[u8]) -> bool {
    let Some(rest) = b.strip_prefix(b"\x1b") else { return false };
    match rest.first() {
        // CSI: ESC [ params final, with a cursor report (R), device
        // attributes (c), a status report (n), keyboard flags (u) or a mode
        // report ($y). Only private (?, >) ones and position reports.
        Some(b'[') => {
            let body = &rest[1..];
            let Some((&last, params)) = body.split_last() else { return false };
            let private = matches!(params.first(), Some(b'?' | b'>' | b'='));
            let digits = params.iter().all(|c| c.is_ascii_digit() || matches!(c, b';' | b'?' | b'>' | b'=' | b'$'));
            digits && (last == b'R' && params.contains(&b';') || private && matches!(last, b'c' | b'n' | b'u' | b'y'))
        }
        // OSC 4/10/11/12 color answers, DCS answers (XTVERSION, DECRQSS).
        Some(b']') => (rest.starts_with(b"]10;") || rest.starts_with(b"]11;") || rest.starts_with(b"]12;") || rest.starts_with(b"]4;")) && rest.windows(4).any(|w| w == b"rgb:"),
        Some(b'P') => b.ends_with(b"\x1b\\"),
        _ => false,
    }
}

/// A connection to the host.
pub struct Client {
    s: UnixStream,
}

impl Client {
    /// Connects to a running host (no start).
    pub fn connect(dir: &Path) -> std::io::Result<Client> {
        let s = UnixStream::connect(socket(dir))?;
        s.set_read_timeout(Some(Duration::from_secs(15)))?;
        Ok(Client { s })
    }

    pub fn call(&mut self, req: &Value) -> anyhow::Result<Value> {
        write_frame(&mut self.s, JSON, req.to_string().as_bytes())?;
        let (k, p) = read_frame(&mut self.s)?;
        if k != JSON {
            bail!("the terminal host answered with a frame of kind {k}");
        }
        let v: Value = serde_json::from_slice(&p)?;
        if let Some(e) = v["error"].as_str() {
            bail!("{e}");
        }
        Ok(v)
    }

    pub fn stream(self) -> UnixStream {
        self.s
    }
}

/// Calls the host, starting it when none runs (or it was closing).
pub fn call(dir: &Path, req: Value) -> anyhow::Result<Value> {
    let mut last = None;
    for _ in 0..3 {
        match ensure(dir).and_then(|mut c| c.call(&req)) {
            Ok(v) => return Ok(v),
            Err(e) if e.to_string() == host::CLOSING || e.downcast_ref::<std::io::Error>().is_some() => {
                last = Some(e);
                std::thread::sleep(Duration::from_millis(150));
            }
            Err(e) => return Err(e),
        }
    }
    Err(last.unwrap_or_else(|| anyhow!("the terminal host did not answer")))
}

/// Calls a host only if one runs: None when none does.
pub fn call_running(dir: &Path, req: Value) -> Option<Value> {
    Client::connect(dir).ok()?.call(&req).ok()
}

/// How a host is started: its own process (`awak pty-host`), or, in tests,
/// a thread of the test binary (which has no such command).
fn launch(dir: &Path, takeover: bool) -> anyhow::Result<()> {
    if cfg!(test) {
        let d = dir.to_path_buf();
        std::thread::spawn(move || {
            if let Err(e) = host::run(&d, takeover) {
                eprintln!("pty host: {e:#}");
            }
        });
        return Ok(());
    }
    use std::os::unix::process::CommandExt;
    let exe = std::env::current_exe()?;
    let log = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("pty-host.log"))?;
    let mut c = std::process::Command::new(exe);
    c.arg("pty-host").arg("--dir").arg(dir);
    if takeover {
        c.arg("--takeover");
    }
    c.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(log);
    // Its own session: no terminal of awak's, no signal to awak's group.
    unsafe {
        c.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    let mut child = c.spawn()?;
    // Reaped when it ends, while this awak runs.
    std::thread::spawn(move || child.wait());
    Ok(())
}

/// A lock held while a host is being started, so two awaks (or two
/// threads) do not start two.
fn start_lock(dir: &Path) -> anyhow::Result<std::fs::File> {
    use std::os::unix::io::AsRawFd;
    let f = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(dir.join("pty-start.lock"))?;
    if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX) } != 0 {
        bail!("could not lock {}", dir.join("pty-start.lock").display());
    }
    Ok(f)
}

/// The folder ready: made (only the user's) if it is not there.
fn prepare(dir: &Path) -> anyhow::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    if !dir.is_dir() {
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    }
    Ok(())
}

/// A connection to the host, started if none runs.
pub fn ensure(dir: &Path) -> anyhow::Result<Client> {
    if let Ok(c) = Client::connect(dir) {
        return Ok(c);
    }
    prepare(dir)?;
    let _lock = start_lock(dir)?;
    if let Ok(c) = Client::connect(dir) {
        return Ok(c);
    }
    launch(dir, false)?;
    wait_for(dir, None)
}

/// Waits (up to 10 s) for a host to answer, one other than `not` if given.
fn wait_for(dir: &Path, not: Option<&str>) -> anyhow::Result<Client> {
    for _ in 0..200 {
        if let Ok(mut c) = Client::connect(dir)
            && let Ok(v) = c.call(&json!({"op": "hello"}))
            && not.is_none_or(|h| v["host"].as_str() != Some(h))
        {
            return Client::connect(dir).map_err(Into::into);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    bail!("the terminal host did not start (see {})", dir.join("pty-host.log").display())
}

/// Replaces the running host with a new one (this binary), which takes its
/// sessions over: they keep running. Nothing to do when none runs.
pub fn restart(dir: &Path) -> anyhow::Result<()> {
    let Some(old) = call_running(dir, json!({"op": "hello"})) else { return Ok(()) };
    let _lock = start_lock(dir)?;
    launch(dir, true)?;
    // Up once one other than the old one answers.
    wait_for(dir, old["host"].as_str())?;
    Ok(())
}

/// At awak's start: a host from another awak version hands its sessions to
/// one of this version.
pub fn upgrade(dir: &Path) {
    if let Some(v) = call_running(dir, json!({"op": "hello"}))
        && (v["version"].as_str() != Some(crate::update::CURRENT) || v["proto"].as_u64() != Some(PROTO))
        && let Err(e) = restart(dir)
    {
        tracing::warn!("terminal host upgrade: {e:#}");
    }
}

/// The detach key: ctrl-b, then d (as tmux); ctrl-b twice types one.
const PREFIX: u8 = 0x02;

/// Keys typed into `awak pty attach`, with ctrl-b d taken out.
#[derive(Default)]
struct Keys {
    prefixed: bool,
}

impl Keys {
    /// What to type in, and whether to detach.
    fn feed(&mut self, b: &[u8]) -> (Vec<u8>, bool) {
        let mut out = Vec::with_capacity(b.len());
        for &c in b {
            if self.prefixed {
                self.prefixed = false;
                match c {
                    b'd' => return (out, true),
                    PREFIX => out.push(PREFIX),
                    c => out.extend_from_slice(&[PREFIX, c]),
                }
            } else if c == PREFIX {
                self.prefixed = true;
            } else {
                out.push(c);
            }
        }
        (out, false)
    }
}

/// `awak pty attach`: this terminal shows the session and types into it,
/// until it ends (its exit code), the user detaches (ctrl-b d) or closes
/// the terminal. A host that restarts meanwhile is attached again.
/// `hint`: say how to detach (not in awak's own terminal widget).
pub fn attach_cli(dir: &Path, id: &str, hint: bool) -> anyhow::Result<i32> {
    if hint {
        eprintln!("awak: attached to {id}; ctrl-b d detaches (it keeps running).");
        // In the window's title too: the screen is drawn over this line.
        eprint!("\x1b]2;awak {id} · ctrl-b d detaches\x07");
    }
    use std::os::unix::io::AsRawFd;
    let tty = std::io::stdin().as_raw_fd();
    let size = || {
        let mut ws: libc::winsize = unsafe { std::mem::zeroed() };
        let ok = unsafe { libc::ioctl(libc::STDOUT_FILENO, libc::TIOCGWINSZ, &mut ws) } == 0 && ws.ws_col > 0;
        if ok { (ws.ws_col, ws.ws_row) } else { (100, 40) }
    };
    let saved = unsafe {
        let mut t: libc::termios = std::mem::zeroed();
        (libc::tcgetattr(tty, &mut t) == 0).then(|| {
            let mut raw = t;
            libc::cfmakeraw(&mut raw);
            libc::tcsetattr(tty, libc::TCSANOW, &raw);
            t
        })
    };
    let restore = || {
        if let Some(t) = saved {
            unsafe { libc::tcsetattr(tty, libc::TCSANOW, &t) };
        }
    };
    let r = attach_loop(dir, id, size);
    restore();
    if let Ok(Detach::Detached) = r {
        eprintln!("\r\n[detached from {id}: it keeps running]");
    }
    r.map(|d| match d {
        Detach::Exited(c) => c,
        Detach::Detached => 0,
    })
}

enum Detach {
    /// The session ended (its exit code), or attaching failed (1).
    Exited(i32),
    /// ctrl-b d, or this terminal closed.
    Detached,
}

fn attach_loop(dir: &Path, id: &str, size: impl Fn() -> (u16, u16) + Send + Copy + 'static) -> anyhow::Result<Detach> {
    let (in_tx, in_rx) = std::sync::mpsc::channel::<Option<Vec<u8>>>();
    // Keys from this terminal; None: it closed.
    {
        let tx = in_tx.clone();
        std::thread::spawn(move || {
            let mut b = [0u8; 4096];
            let mut stdin = std::io::stdin().lock();
            loop {
                match stdin.read(&mut b) {
                    Ok(0) | Err(_) => {
                        let _ = tx.send(None);
                        return;
                    }
                    Ok(n) => {
                        if tx.send(Some(b[..n].to_vec())).is_err() {
                            return;
                        }
                    }
                }
            }
        });
    }
    let in_rx = std::sync::Arc::new(std::sync::Mutex::new(in_rx));
    let mut tries = 0;
    loop {
        let (cols, rows) = size();
        let s = match Client::connect(dir) {
            Ok(mut c) => match c.call(&json!({"op": "attach", "id": id, "cols": cols, "rows": rows})) {
                Ok(_) => c.stream(),
                // No such session (it ended, or never was).
                Err(e) if e.downcast_ref::<std::io::Error>().is_none() => {
                    eprintln!("\r\nawak: {e}\r");
                    return Ok(Detach::Exited(1));
                }
                Err(e) => {
                    tries += 1;
                    if tries > 50 {
                        eprintln!("\r\nawak: {id}: {e}\r");
                        return Ok(Detach::Exited(1));
                    }
                    std::thread::sleep(Duration::from_millis(100));
                    continue;
                }
            },
            Err(e) => {
                tries += 1;
                // A host being replaced: a few seconds to come back.
                if tries > 50 {
                    eprintln!("\r\nawak: {id}: {e}\r");
                    return Ok(Detach::Exited(1));
                }
                std::thread::sleep(Duration::from_millis(100));
                continue;
            }
        };
        tries = 0;
        s.set_read_timeout(None)?;
        let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        // To the host: keys and size changes.
        let up = {
            let (mut w, rx, done) = (s.try_clone()?, in_rx.clone(), done.clone());
            std::thread::spawn(move || {
                let mut last = size();
                let rx = rx.lock().unwrap();
                let mut keys = Keys::default();
                // Detaching or a closed terminal: the connection closes too,
                // so the reading below ends.
                let leave = |w: &UnixStream| {
                    let _ = w.shutdown(std::net::Shutdown::Both);
                    true
                };
                while !done.load(std::sync::atomic::Ordering::Relaxed) {
                    match rx.recv_timeout(Duration::from_millis(200)) {
                        Ok(Some(b)) => {
                            let (b, detach) = keys.feed(&b);
                            if !b.is_empty() && write_frame(&mut w, DATA, &b).is_err() {
                                return false;
                            }
                            if detach {
                                return leave(&w);
                            }
                        }
                        Ok(None) => return leave(&w),
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                        Err(_) => return leave(&w),
                    }
                    let now = size();
                    if now != last {
                        last = now;
                        if write_frame(&mut w, SIZE, &size_payload(now.0, now.1)).is_err() {
                            return false;
                        }
                    }
                }
                false
            })
        };
        let mut r = s.try_clone()?;
        let mut out = std::io::stdout();
        let exit = loop {
            match read_frame(&mut r) {
                Ok((DATA, b)) => {
                    let _ = out.write_all(&b);
                    let _ = out.flush();
                }
                Ok((EXIT, b)) => break Some(String::from_utf8_lossy(&b).parse::<i32>().unwrap_or(0)),
                Ok(_) => {}
                Err(_) => break None,
            }
        };
        done.store(true, std::sync::atomic::Ordering::Relaxed);
        let _ = s.shutdown(std::net::Shutdown::Both);
        let closed = up.join().unwrap_or(false);
        if closed {
            return Ok(Detach::Detached);
        }
        if let Some(code) = exit {
            return Ok(Detach::Exited(code));
        }
        // The host went away without saying the session ended: it is being
        // replaced, or the session is gone (the next attach says which).
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ctrl_b_d_detaches() {
        let mut k = Keys::default();
        assert_eq!(k.feed(b"ab"), (b"ab".to_vec(), false));
        assert_eq!(k.feed(b"x\x02\x02y"), (b"x\x02y".to_vec(), false), "ctrl-b twice types one");
        assert_eq!(k.feed(b"\x02c"), (b"\x02c".to_vec(), false), "another key after it goes in as is");
        assert_eq!(k.feed(b"z\x02"), (b"z".to_vec(), false));
        assert_eq!(k.feed(b"d"), (vec![], true), "ctrl-b, then d, even split across reads");
    }

    #[test]
    fn keys_and_replies() {
        assert_eq!(key_bytes("Enter", false).unwrap(), b"\r");
        assert_eq!(key_bytes("Down", false).unwrap(), b"\x1b[B");
        assert_eq!(key_bytes("Down", true).unwrap(), b"\x1bOB");
        assert_eq!(key_bytes("C-c", false).unwrap(), b"\x03");
        assert_eq!(key_bytes("Nope", false), None);
        for r in ["\x1b[12;40R", "\x1b[?62;22c", "\x1b[?0u", "\x1b]11;rgb:1616/1616/1616\x1b\\", "\x1bP>|xterm(1)\x1b\\"] {
            assert!(is_reply(r.as_bytes()), "{r:?} is an answer");
        }
        for k in ["\x1b[A", "\x1bOB", "hello", "\x1b", "\x1b[200~x\x1b[201~", "\x1b[13;2u"] {
            assert!(!is_reply(k.as_bytes()), "{k:?} is typed");
        }
    }
}
