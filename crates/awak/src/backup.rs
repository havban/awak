//! Backup and restore, to move awak to another computer: one .tar.gz with
//! awak's data folder (chats, crew memory, jobs, reviews, replies, settings)
//! and, of each Claude account, what makes its sessions and memory
//! (`projects/`, CLAUDE.md, settings, skills, agents, commands). Not the
//! account's sign-in (`.credentials.json`; on a Mac it is in the Keychain):
//! each computer signs in once. Rebuildable things stay out too (the hidden
//! browser's profile, the extension's copy, the Android build).
//!
//! A restore runs when awak starts (`<data>/restore-pending` names the
//! file), before anything is loaded: the data folder in use is kept aside
//! (`<data>.before-restore-<time>`), the backup goes in its place, and the
//! accounts' files over theirs. On a computer whose home folder differs,
//! paths are changed to the new home, so chats and sessions carry on.

use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use chrono::Utc;
use serde_json::{Value, json};

use crate::app::Shared;

/// What an account folder contributes.
const ACCOUNT_PARTS: &[&str] = &["projects", "CLAUDE.md", "settings.json", "skills", "agents", "commands"];
/// Left out of awak's data folder: live, rebuildable or another backup.
const SKIP: &[&str] = &["awak.sock", "awak.lock", "browser", "chrome-extension", "android", "restore-pending", "backups"];
/// Automatic backups kept in the backup folder.
const KEEP: usize = 7;

fn home() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| ".".into()))
}

/// Each account's id and its Claude folder.
fn accounts(app: &Shared, home: &Path) -> Vec<(String, PathBuf)> {
    app.accounts()
        .into_iter()
        .map(|a| {
            let dir = if a.config_dir.trim().is_empty() {
                std::env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from).unwrap_or_else(|| home.join(".claude"))
            } else {
                PathBuf::from(crate::ops::expand(a.config_dir.trim()))
            };
            (a.id, dir)
        })
        .collect()
}

/// Where a backup goes: the folder asked for, else Settings' backup
/// folder, else ~/Downloads (else the data folder's backups/).
pub fn folder(app: &Shared, to: Option<&str>) -> PathBuf {
    let set = app.settings().backup_folder;
    match to.map(str::trim).filter(|t| !t.is_empty()).or(Some(set.trim()).filter(|t| !t.is_empty())) {
        Some(d) => PathBuf::from(crate::ops::expand(d)),
        None => Some(home().join("Downloads")).filter(|d| d.is_dir()).unwrap_or_else(|| app.data.join("backups")),
    }
}

/// Writes a backup into `dir` and returns the file.
pub fn make(app: &Shared, dir: &Path) -> anyhow::Result<PathBuf> {
    make_in(app, dir, &home())
}

fn make_in(app: &Shared, dir: &Path, home: &Path) -> anyhow::Result<PathBuf> {
    std::fs::create_dir_all(dir).with_context(|| format!("making {}", dir.display()))?;
    let host = gethostname();
    let name = format!("awak-backup-{host}-{}.tar.gz", chrono::Local::now().format("%Y%m%d-%H%M"));
    let out = dir.join(&name);
    let tmp = dir.join(format!(".{name}.part"));
    let file = {
        use std::os::unix::fs::OpenOptionsExt;
        // It holds the web token and chats: only the owner reads it.
        std::fs::OpenOptions::new().create(true).write(true).truncate(true).mode(0o600).open(&tmp)?
    };
    let mut tar = tar::Builder::new(flate2::write::GzEncoder::new(file, flate2::Compression::default()));
    tar.follow_symlinks(false);
    let accounts = accounts(app, home);
    let manifest = json!({
        "awak": crate::update::CURRENT,
        "made_at": Utc::now(),
        "host": host,
        "home": home,
        "data": app.data,
        "accounts": accounts.iter().map(|(id, d)| (id.clone(), json!(d))).collect::<serde_json::Map<_, _>>(),
    });
    let bytes = serde_json::to_vec_pretty(&manifest)?;
    let mut h = tar::Header::new_gnu();
    h.set_size(bytes.len() as u64);
    h.set_mode(0o600);
    h.set_mtime(Utc::now().timestamp() as u64);
    h.set_cksum();
    tar.append_data(&mut h, "manifest.json", bytes.as_slice())?;
    add_dir(&mut tar, &app.data, Path::new("awak"), &|rel| {
        let first = rel.components().next().map(|c| c.as_os_str().to_string_lossy().to_string()).unwrap_or_default();
        !SKIP.contains(&first.as_str()) && !rel.to_string_lossy().ends_with(".tmp")
    })?;
    for (id, d) in &accounts {
        for part in ACCOUNT_PARTS {
            let p = d.join(part);
            let to = Path::new("claude").join(id).join(part);
            if p.is_dir() {
                add_dir(&mut tar, &p, &to, &|_| true)?;
            } else if p.is_file() {
                tar.append_path_with_name(&p, &to)?;
            }
        }
    }
    tar.into_inner()?.finish()?;
    std::fs::rename(&tmp, &out)?;
    Ok(out)
}

/// Adds a folder's files under `to`, those `keep` lets through (by their
/// path inside it). Files that vanish meanwhile (a live log) are skipped.
fn add_dir<W: std::io::Write>(tar: &mut tar::Builder<W>, from: &Path, to: &Path, keep: &dyn Fn(&Path) -> bool) -> anyhow::Result<()> {
    let mut stack = vec![PathBuf::new()];
    while let Some(rel) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(from.join(&rel)) else { continue };
        for e in rd.flatten() {
            let r = rel.join(e.file_name());
            if !keep(&r) {
                continue;
            }
            let Ok(t) = e.file_type() else { continue };
            if t.is_dir() {
                stack.push(r);
            } else if t.is_file() {
                let _ = tar.append_path_with_name(e.path(), to.join(&r));
            }
        }
    }
    Ok(())
}

fn gethostname() -> String {
    let h = std::process::Command::new("hostname").arg("-s").output().ok().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default();
    let h: String = h.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').collect();
    if h.is_empty() { "computer".into() } else { h }
}

/// What a backup holds (its manifest), read without unpacking it.
pub fn manifest(file: &Path) -> anyhow::Result<Value> {
    let mut a = tar::Archive::new(flate2::read::GzDecoder::new(File::open(file).with_context(|| format!("opening {}", file.display()))?));
    for e in a.entries()? {
        let mut e = e?;
        if e.path()? == Path::new("manifest.json") {
            let mut s = String::new();
            e.read_to_string(&mut s)?;
            return Ok(serde_json::from_str(&s)?);
        }
    }
    bail!("{} is not an awak backup (no manifest.json)", file.display())
}

/// Asks for a restore at the next start (the app then restarts).
pub fn schedule_restore(data: &Path, file: &Path) -> anyhow::Result<()> {
    manifest(file)?;
    let file = std::fs::canonicalize(file)?;
    std::fs::write(data.join("restore-pending"), file.display().to_string())?;
    Ok(())
}

/// At start: a restore asked for, done before awak loads anything.
pub fn apply_pending(data: &Path) {
    apply_pending_in(data, &home())
}

fn apply_pending_in(data: &Path, home: &Path) {
    let Ok(file) = std::fs::read_to_string(data.join("restore-pending")) else { return };
    let _ = std::fs::remove_file(data.join("restore-pending"));
    match restore(data, Path::new(file.trim()), home) {
        Ok(aside) => eprintln!("awak: restored {} (the data before it is in {})", file.trim(), aside.display()),
        Err(e) => eprintln!("awak: restore of {} failed: {e:#}", file.trim()),
    }
}

/// Puts a backup in place (awak not running). Returns where the data
/// folder that was in use went.
pub fn restore(data: &Path, file: &Path, home: &Path) -> anyhow::Result<PathBuf> {
    let m = manifest(file)?;
    let old_home = m["home"].as_str().unwrap_or("").trim_end_matches('/').to_string();
    let new_home = home.display().to_string().trim_end_matches('/').to_string();
    let moved = !old_home.is_empty() && old_home != new_home;
    // Where each account's files go here: its folder in the backup's
    // settings, under this home.
    let account_dir = |id: &str| -> PathBuf {
        let d = m["accounts"][id].as_str().unwrap_or("");
        let d = if moved && d.starts_with(&old_home) { format!("{new_home}{}", &d[old_home.len()..]) } else { d.to_string() };
        if d.is_empty() { home.join(".claude") } else { PathBuf::from(d) }
    };
    let aside = data.with_file_name(format!("{}.before-restore-{}", data.file_name().and_then(|n| n.to_str()).unwrap_or("awak"), chrono::Local::now().format("%Y%m%d-%H%M%S")));
    if data.exists() {
        std::fs::rename(data, &aside).with_context(|| format!("keeping {} aside", data.display()))?;
    }
    std::fs::create_dir_all(data)?;
    let mut a = tar::Archive::new(flate2::read::GzDecoder::new(File::open(file)?));
    for e in a.entries()? {
        let mut e = e?;
        let p = e.path()?.into_owned();
        let mut parts = p.components().map(|c| c.as_os_str().to_string_lossy().to_string());
        let target = match parts.next().as_deref() {
            Some("awak") => data.join(parts.collect::<PathBuf>()),
            Some("claude") => {
                let Some(id) = parts.next() else { continue };
                let rest: PathBuf = parts.collect();
                // Sessions are kept by folder names made from the project's
                // path: those follow the new home.
                let rest = if moved { PathBuf::from(rest.display().to_string().replacen(&encode(&old_home), &encode(&new_home), 1)) } else { rest };
                account_dir(&id).join(rest)
            }
            _ => continue,
        };
        // Only plain paths inside the targets.
        if p.components().any(|c| matches!(c, std::path::Component::ParentDir | std::path::Component::RootDir)) {
            continue;
        }
        if let Some(dir) = target.parent() {
            std::fs::create_dir_all(dir)?;
        }
        e.unpack(&target)?;
    }
    if moved {
        for name in ["workspaces.json", "crews.json", "jobs.json", "settings.json", "schedules.json", "pagewatches.json", "reviews.json"] {
            let p = data.join(name);
            if let Ok(s) = std::fs::read_to_string(&p) {
                std::fs::write(&p, s.replace(&old_home, &new_home))?;
            }
        }
    }
    Ok(aside)
}

/// Claude Code's folder name for a project path: / and . become -.
fn encode(path: &str) -> String {
    path.chars().map(|c| if c == '/' || c == '.' { '-' } else { c }).collect()
}

/// The automatic backup (Settings: a folder, every so many hours): due when
/// the newest one there is older than that. Keeps the last KEEP.
pub fn auto(app: &Shared) {
    let s = app.settings();
    if s.backup_folder.trim().is_empty() || s.backup_hours == 0 {
        return;
    }
    let dir = PathBuf::from(crate::ops::expand(s.backup_folder.trim()));
    let mut ours = backups_in(&dir);
    let due = ours.last().is_none_or(|(_, t)| t.elapsed().map(|e| e.as_secs() >= u64::from(s.backup_hours) * 3600).unwrap_or(true));
    if !due {
        return;
    }
    match make(app, &dir) {
        Ok(f) => {
            tracing::info!("backup: {}", f.display());
            ours = backups_in(&dir);
            for (p, _) in ours.iter().take(ours.len().saturating_sub(KEEP)) {
                let _ = std::fs::remove_file(p);
            }
        }
        Err(e) => app.notify(None, "Backup failed".into(), format!("{e:#}")),
    }
}

/// This computer's backups in a folder, oldest first.
fn backups_in(dir: &Path) -> Vec<(PathBuf, std::time::SystemTime)> {
    let prefix = format!("awak-backup-{}-", gethostname());
    let mut v: Vec<(PathBuf, std::time::SystemTime)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with(&prefix) && e.file_name().to_string_lossy().ends_with(".tar.gz"))
        .filter_map(|e| Some((e.path(), e.metadata().ok()?.modified().ok()?)))
        .collect();
    v.sort_by_key(|x| x.1);
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_backup_moves_to_another_home() {
        let root = crate::test_dir().join(format!("awak-backup-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (old, new) = (root.join("old-home"), root.join("new-home"));
        // The first computer: awak's data, and a Claude account with a session.
        let data = old.join("awak-data");
        let app = std::sync::Arc::new(crate::app::App::load(data.clone(), "claude".into(), String::new()).unwrap());
        let mut s = app.settings();
        s.accounts = vec![crate::app::Account { id: "work".into(), name: "Work".into(), config_dir: old.join(".claude-work").display().to_string(), agent: Default::default() }];
        app.save_settings(s);
        std::fs::write(data.join("workspaces.json"), format!("[{{\"cwd\": \"{}/projects/shop\"}}]", old.display())).unwrap();
        std::fs::create_dir_all(data.join("crew/rina")).unwrap();
        std::fs::write(data.join("crew/rina/MEMORY.md"), "Rina remembers the deploy steps.").unwrap();
        std::fs::create_dir_all(data.join("browser/Default")).unwrap();
        std::fs::write(data.join("browser/Default/Cookies"), "x").unwrap();
        let proj = old.join(".claude-work/projects").join(encode(&format!("{}/projects/shop", old.display())));
        std::fs::create_dir_all(&proj).unwrap();
        std::fs::write(proj.join("abc.jsonl"), "{\"session\": 1}\n").unwrap();
        std::fs::write(old.join(".claude-work/.credentials.json"), "secret").unwrap();
        std::fs::write(old.join(".claude-work/CLAUDE.md"), "Be brief.").unwrap();
        let file = make_in(&app, &root.join("out"), &old).unwrap();
        assert_eq!(manifest(&file).unwrap()["accounts"]["work"], json!(old.join(".claude-work")));

        // The new computer: another home.
        let data2 = new.join("awak-data");
        std::fs::create_dir_all(&data2).unwrap();
        std::fs::write(data2.join("settings.json"), "{}").unwrap();
        schedule_restore(&data2, &file).unwrap();
        apply_pending_in(&data2, &new);
        assert_eq!(std::fs::read_to_string(data2.join("crew/rina/MEMORY.md")).unwrap(), "Rina remembers the deploy steps.");
        assert!(std::fs::read_to_string(data2.join("workspaces.json")).unwrap().contains(&format!("{}/projects/shop", new.display())), "paths follow the new home");
        assert!(!data2.join("browser").exists(), "the hidden browser's profile stays behind");
        let proj2 = new.join(".claude-work/projects").join(encode(&format!("{}/projects/shop", new.display())));
        assert!(proj2.join("abc.jsonl").is_file(), "the session, under the new project folder name");
        assert!(new.join(".claude-work/CLAUDE.md").is_file());
        assert!(!new.join(".claude-work/.credentials.json").exists(), "never the sign-in");
        assert!(std::fs::read_dir(&new).unwrap().flatten().any(|e| e.file_name().to_string_lossy().starts_with("awak-data.before-restore-")), "the data in use kept aside");
        let _ = std::fs::remove_dir_all(&root);
    }
}
