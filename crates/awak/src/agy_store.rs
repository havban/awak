//! Where Antigravity keeps its conversations: on disk as it does itself,
//! or in memory (Settings: agy_in_memory, Linux only).
//!
//! `agy` saves a whole reply again for every piece of it that streams in,
//! and has no setting for that, so a long reply writes many times its size.
//! In memory its conversations folder is a link to a folder in /dev/shm,
//! which a reboot empties: a chat then goes on from awak's own record
//! (transfer::again). The folder is only changed while no `agy` runs, and
//! what was on disk is set aside, never deleted.

use std::os::unix::fs::{DirBuilderExt, MetadataExt, symlink};
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};

use crate::app::Shared;

/// In memory, the oldest conversations go past this much.
const ROOM: u64 = 512 * 1024 * 1024;
/// … but none used within this long.
const RECENT: std::time::Duration = std::time::Duration::from_secs(24 * 3600);

/// Whether this system has the memory folder.
pub fn supported() -> bool {
    cfg!(target_os = "linux") && Path::new("/dev/shm").is_dir()
}

/// The three folders: agy's own, the one in memory, and what was on disk
/// when it moved there.
struct Store {
    conv: PathBuf,
    mem: PathBuf,
    disk: PathBuf,
}

fn uid() -> u32 {
    // SAFETY: getuid only returns a number and cannot fail.
    unsafe { libc::getuid() }
}

fn store() -> Option<Store> {
    let home = std::env::var("HOME").ok().filter(|h| !h.is_empty())?;
    let base = Path::new(&home).join(".gemini/antigravity-cli");
    Some(Store { conv: base.join("conversations"), mem: PathBuf::from(format!("/dev/shm/awak-agy-{}", uid())), disk: base.join("conversations-on-disk") })
}

/// The memory folder, only the user's: /dev/shm is open to every user, so
/// one that somebody else made (or a link) is refused.
fn own_dir(dir: &Path) -> anyhow::Result<()> {
    match std::fs::DirBuilder::new().mode(0o700).create(dir) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e).with_context(|| format!("could not make {}", dir.display())),
    }
    let m = std::fs::symlink_metadata(dir)?;
    if !m.is_dir() || m.uid() != uid() || m.mode() & 0o077 != 0 {
        bail!("{} is not a folder of this user alone", dir.display());
    }
    Ok(())
}

/// A conversation's files by its id: the database and what SQLite keeps
/// beside it. They only make sense together.
fn files(dir: &Path, id: &str) -> Vec<PathBuf> {
    ["db", "db-wal", "db-shm", "db-journal"].iter().map(|x| dir.join(format!("{id}.{x}"))).filter(|p| p.is_file()).collect()
}

fn ids(dir: &Path) -> Vec<String> {
    let Ok(d) = std::fs::read_dir(dir) else { return vec![] };
    d.flatten().filter_map(|e| e.file_name().to_str()?.strip_suffix(".db").map(str::to_string)).collect()
}

/// Moves a conversation to another folder, in place of any copy there.
fn bring(from: &Path, to: &Path, id: &str) -> std::io::Result<()> {
    let have = files(from, id);
    for f in files(to, id) {
        std::fs::remove_file(f)?;
    }
    for f in &have {
        if let Some(n) = f.file_name() {
            std::fs::copy(f, to.join(n))?;
        }
    }
    for f in have {
        std::fs::remove_file(f)?;
    }
    Ok(())
}

impl Store {
    fn in_memory(&self) -> bool {
        std::fs::read_link(&self.conv).is_ok_and(|t| t == self.mem)
    }

    /// Makes the folder what the setting says. `busy`: an agy runs, so it
    /// waits. Whether it is so now.
    fn sync(&self, on: bool, busy: impl Fn() -> bool) -> anyhow::Result<bool> {
        if on {
            own_dir(&self.mem)?;
            if self.in_memory() {
                return Ok(true);
            }
            if std::fs::read_link(&self.conv).is_ok() {
                bail!("{} is already a link to somewhere else", self.conv.display());
            }
            if busy() {
                return Ok(false);
            }
            if self.conv.is_dir() {
                if self.disk.exists() {
                    for id in ids(&self.conv) {
                        bring(&self.conv, &self.disk, &id)?;
                    }
                    // Not empty: something of its own is in it.
                    std::fs::remove_dir(&self.conv).with_context(|| format!("{} has other files in it", self.conv.display()))?;
                } else {
                    std::fs::rename(&self.conv, &self.disk)?;
                }
            } else if let Some(p) = self.conv.parent() {
                std::fs::create_dir_all(p)?;
            }
            if let Err(e) = symlink(&self.mem, &self.conv) {
                let _ = std::fs::rename(&self.disk, &self.conv);
                return Err(e.into());
            }
            return Ok(true);
        }
        // Back on disk: what was set aside, then what is newer in memory.
        let linked = self.in_memory();
        if !linked && !self.disk.exists() {
            return Ok(true);
        }
        if busy() {
            return Ok(false);
        }
        if linked {
            std::fs::remove_file(&self.conv)?;
        }
        std::fs::create_dir_all(&self.conv)?;
        if own_dir(&self.mem).is_ok() {
            for id in ids(&self.mem) {
                bring(&self.mem, &self.conv, &id)?;
            }
        }
        for from in [self.disk.clone(), self.disk.join("older")] {
            for id in ids(&from) {
                if files(&self.conv, &id).is_empty() {
                    bring(&from, &self.conv, &id)?;
                }
            }
        }
        // Gone once empty; else what is in it stays.
        let _ = std::fs::remove_dir(self.disk.join("older"));
        if std::fs::remove_dir(&self.disk).is_err() {
            let kept = self.conv.with_file_name(format!("conversations-older-{}", chrono::Utc::now().timestamp()));
            std::fs::rename(&self.disk, kept)?;
        }
        Ok(true)
    }

    /// A conversation from before the move to memory, for a chat that goes
    /// on with it. Its copy on disk is set apart: it is old from now on.
    fn fetch(&self, id: &str) -> std::io::Result<()> {
        if !self.in_memory() || !files(&self.mem, id).is_empty() || files(&self.disk, id).is_empty() {
            return Ok(());
        }
        for f in files(&self.disk, id) {
            if let Some(n) = f.file_name() {
                std::fs::copy(&f, self.mem.join(n))?;
            }
        }
        let older = self.disk.join("older");
        std::fs::create_dir_all(&older)?;
        bring(&self.disk, &older, id)
    }

    /// Removes the oldest conversations in memory past `room`, not those in
    /// `keep` or changed within `recent`.
    fn prune(&self, room: u64, recent: std::time::Duration, keep: &[String]) {
        if !self.in_memory() {
            return;
        }
        let mut all: Vec<(std::time::SystemTime, u64, String)> = ids(&self.mem)
            .into_iter()
            .filter_map(|id| {
                let m: Vec<_> = files(&self.mem, &id).iter().filter_map(|f| f.metadata().ok()).collect();
                Some((m.iter().filter_map(|m| m.modified().ok()).max()?, m.iter().map(|m| m.len()).sum(), id))
            })
            .collect();
        all.sort();
        let mut total: u64 = all.iter().map(|x| x.1).sum();
        for (at, size, id) in all {
            if total <= room {
                break;
            }
            if keep.contains(&id) || at.elapsed().is_ok_and(|e| e < recent) || at.elapsed().is_err() {
                continue;
            }
            for f in files(&self.mem, &id) {
                let _ = std::fs::remove_file(f);
            }
            total -= size;
        }
    }
}

/// Whether an `agy` of this user runs, awak's or one in a terminal.
fn running() -> bool {
    let Ok(d) = std::fs::read_dir("/proc") else { return false };
    d.flatten().filter(|e| e.file_name().to_str().is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit()))).any(|e| {
        std::fs::read_link(e.path().join("exe")).is_ok_and(|x| {
            let n = x.file_name().and_then(|n| n.to_str()).unwrap_or("");
            n.trim_end_matches(" (deleted)") == "agy"
        })
    })
}

static BUSY: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Follows the setting (at start, every minute, and before a chat starts):
/// a change waits until no agy runs. After a reboot this makes the memory
/// folder again.
pub fn check(app: &Shared) {
    if !supported() {
        return;
    }
    let _one = BUSY.lock().unwrap_or_else(|e| e.into_inner());
    let Some(s) = store() else { return };
    match s.sync(app.settings().agy_in_memory, running) {
        Ok(_) => {
            let keep: Vec<String> = app.list().into_iter().filter(|w| app.procs.lock().unwrap().contains_key(&w.id)).filter_map(|w| w.session_id).collect();
            s.prune(ROOM, RECENT, &keep);
        }
        Err(e) => tracing::warn!("Antigravity's conversations: {e:#}"),
    }
}

/// Before a chat resumes conversation `id`: whether agy still has it.
pub fn has(app: &Shared, id: &str) -> bool {
    check(app);
    let Some(s) = store() else { return true };
    if supported()
        && let Err(e) = s.fetch(id)
    {
        tracing::warn!("Antigravity's conversation {id}: {e}");
    }
    !files(&s.conv, id).is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(name: &str) -> (PathBuf, Store) {
        let d = crate::test_dir().join(format!("awak-agy-store-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("cli/conversations")).unwrap();
        let s = Store { conv: d.join("cli/conversations"), mem: d.join("mem"), disk: d.join("cli/conversations-on-disk") };
        (d, s)
    }

    fn put(dir: &Path, name: &str, t: &str) {
        std::fs::write(dir.join(name), t).unwrap();
    }

    fn read(p: PathBuf) -> String {
        std::fs::read_to_string(p).unwrap_or_default()
    }

    #[test]
    fn to_memory_and_back_loses_nothing() {
        let (d, s) = at("round");
        put(&s.conv, "a.db", "a1");
        put(&s.conv, "a.db-wal", "a1 wal");
        put(&s.conv, "b.db", "b1");
        assert!(!s.sync(true, || true).unwrap() && !s.in_memory(), "an agy runs: it waits");
        assert!(s.sync(true, || false).unwrap() && s.in_memory());
        assert_eq!(std::fs::metadata(&s.mem).unwrap().mode() & 0o777, 0o700);
        assert!(s.sync(true, || panic!("nothing to change")).unwrap());
        // A chat goes on with an old one: its newer state is the one kept.
        s.fetch("a").unwrap();
        assert_eq!((read(s.conv.join("a.db")), read(s.conv.join("a.db-wal"))), ("a1".into(), "a1 wal".into()));
        put(&s.conv, "a.db", "a2");
        std::fs::remove_file(s.conv.join("a.db-wal")).unwrap();
        put(&s.conv, "c.db", "c1");
        assert!(s.sync(false, || false).unwrap() && !s.in_memory() && s.conv.is_dir());
        assert_eq!((read(s.conv.join("a.db")), read(s.conv.join("b.db")), read(s.conv.join("c.db"))), ("a2".into(), "b1".into(), "c1".into()));
        assert!(!s.conv.join("a.db-wal").exists(), "an old journal beside a newer database would break it");
        assert!(ids(&s.mem).is_empty());
        assert!(s.sync(false, || panic!("nothing to change")).unwrap());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn after_a_reboot_an_old_copy_does_not_come_back() {
        let (d, s) = at("reboot");
        put(&s.conv, "a.db", "a1");
        s.sync(true, || false).unwrap();
        s.fetch("a").unwrap();
        std::fs::remove_dir_all(&s.mem).unwrap();
        assert!(s.sync(true, || true).unwrap(), "the folder again, even with an agy up");
        s.fetch("a").unwrap();
        assert!(files(&s.conv, "a").is_empty(), "it misses what came later: awak's record is better");
        assert_eq!(read(s.disk.join("older/a.db")), "a1", "still there");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_folder_of_somebody_else_is_refused() {
        let (d, s) = at("foreign");
        put(&s.conv, "a.db", "a1");
        std::fs::create_dir_all(d.join("elsewhere")).unwrap();
        symlink(d.join("elsewhere"), &s.mem).unwrap();
        assert!(s.sync(true, || false).is_err());
        std::fs::remove_file(&s.mem).unwrap();
        std::fs::create_dir(&s.mem).unwrap();
        std::fs::set_permissions(&s.mem, std::os::unix::fs::PermissionsExt::from_mode(0o777)).unwrap();
        assert!(s.sync(true, || false).is_err(), "open to others");
        assert_eq!(read(s.conv.join("a.db")), "a1", "left as it was");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_oldest_go_when_memory_fills_up() {
        let (d, s) = at("prune");
        s.sync(true, || false).unwrap();
        for id in ["a", "b", "c"] {
            put(&s.mem, &format!("{id}.db"), "0123456789");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        s.prune(20, std::time::Duration::from_secs(60), &[]);
        assert_eq!(ids(&s.mem).len(), 3, "used lately");
        s.prune(20, std::time::Duration::ZERO, &["a".into()]);
        let mut left = ids(&s.mem);
        left.sort();
        assert_eq!(left, ["a", "c"], "b is the oldest not open");
        let _ = std::fs::remove_dir_all(&d);
    }
}
