//! Suggestions while typing a message, like Claude Code's own prompt: `/`
//! completes slash commands and skills, `@` completes paths in the
//! workspace's folder. The commands are the ones Claude announces when it
//! starts (its `init` event), remembered per folder in commands.json; a
//! folder Claude has not run in yet gets the list seen last.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::app::Shared;

const MAX: usize = 12;
/// Enough for big repositories; listing stops there.
const MAX_FILES: usize = 50_000;

#[derive(Default, Serialize, Deserialize)]
pub struct Commands {
    by_cwd: HashMap<String, Vec<String>>,
    latest: Vec<String>,
}

pub fn load(data: &Path) -> Commands {
    std::fs::read_to_string(data.join("commands.json")).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

/// The commands and skills known for a folder (without "/"): what Claude
/// announced there, else the latest it announced anywhere.
pub fn known(app: &Shared, cwd: &str) -> Vec<String> {
    let c = app.commands.lock().unwrap();
    c.by_cwd.get(cwd).unwrap_or(&c.latest).clone()
}

/// Remembers the commands Claude announced when it started in `cwd`.
pub fn learn(app: &Shared, cwd: &str, list: Vec<String>) {
    if list.is_empty() {
        return;
    }
    let mut c = app.commands.lock().unwrap();
    if c.by_cwd.get(cwd) == Some(&list) && c.latest == list {
        return;
    }
    c.by_cwd.insert(cwd.to_string(), list.clone());
    c.latest = list;
    if let Ok(s) = serde_json::to_string(&*c) {
        let _ = std::fs::write(app.data.join("commands.json"), s);
    }
}

/// What the token at the cursor completes to: `/name` or `@path` items, each
/// the full replacement for the token (without a trailing space).
pub fn suggest(app: &Shared, cwd: &str, token: &str) -> Vec<String> {
    if let Some(q) = token.strip_prefix('/') {
        let c = app.commands.lock().unwrap();
        let list = c.by_cwd.get(cwd).unwrap_or(&c.latest);
        rank(list.iter().map(String::as_str), q).into_iter().map(|s| format!("/{s}")).collect()
    } else if let Some(q) = token.strip_prefix('@') {
        let files = files(cwd);
        rank(files.iter().map(String::as_str), q).into_iter().map(|s| format!("@{s}")).collect()
    } else {
        vec![]
    }
}

/// The `/` or `@` token ending at byte `cursor` of `text`, if the cursor is
/// in one: `/` only at the start of the message, `@` after a space or a new
/// line (or at the start). Returns the token's start and the token.
#[cfg_attr(not(feature = "gui"), allow(dead_code))]
pub fn token_at(text: &str, cursor: usize) -> Option<(usize, &str)> {
    let cursor = cursor.min(text.len());
    let before = text.get(..cursor)?;
    let start = before.rfind(char::is_whitespace).map(|i| i + before[i..].chars().next().map_or(1, char::len_utf8)).unwrap_or(0);
    let tok = &before[start..];
    if tok.starts_with('@') || (tok.starts_with('/') && before[..start].trim().is_empty()) { Some((start, tok)) } else { None }
}

/// Best matches first: prefix matches, then names containing the query,
/// then (for paths) the query's letters in order; shorter ones first.
fn rank<'a>(items: impl Iterator<Item = &'a str>, q: &str) -> Vec<String> {
    let q = q.to_lowercase();
    let mut scored: Vec<(u8, usize, &str)> = items
        .filter_map(|s| {
            let l = s.to_lowercase();
            let name = l.rsplit('/').find(|p| !p.is_empty()).unwrap_or(&l);
            let score = if q.is_empty() || l.starts_with(&q) || name.starts_with(&q) {
                0
            } else if l.contains(&q) {
                1
            } else if subsequence(&l, &q) {
                2
            } else {
                return None;
            };
            Some((score, s.len(), s))
        })
        .collect();
    scored.sort();
    scored.dedup_by(|a, b| a.2 == b.2);
    scored.into_iter().take(MAX).map(|(_, _, s)| s.to_string()).collect()
}

fn subsequence(s: &str, q: &str) -> bool {
    let mut it = s.chars();
    q.chars().all(|c| it.any(|x| x == c))
}

/// Paths under `cwd` (relative, directories end in `/`): git's list in a
/// repository (tracked and untracked, without ignored files), else a walk
/// that skips hidden folders, node_modules and target. Cached a few seconds,
/// since it runs on every key press.
fn files(cwd: &str) -> Vec<String> {
    static CACHE: Mutex<Option<HashMap<String, (Instant, Vec<String>)>>> = Mutex::new(None);
    if let Some((t, v)) = CACHE.lock().unwrap().get_or_insert_default().get(cwd) {
        if t.elapsed() < Duration::from_secs(10) {
            return v.clone();
        }
    }
    let mut list = git_files(cwd).unwrap_or_else(|| walk(Path::new(cwd)));
    let mut dirs: Vec<String> = list
        .iter()
        .flat_map(|f| f.match_indices('/').map(move |(i, _)| f[..=i].to_string()))
        .collect();
    dirs.sort();
    dirs.dedup();
    list.extend(dirs);
    CACHE.lock().unwrap().get_or_insert_default().insert(cwd.to_string(), (Instant::now(), list.clone()));
    list
}

fn git_files(cwd: &str) -> Option<Vec<String>> {
    let out = std::process::Command::new("git")
        .args(["-C", cwd, "ls-files", "--cached", "--others", "--exclude-standard"])
        .output()
        .ok()
        .filter(|o| o.status.success())?;
    Some(String::from_utf8_lossy(&out.stdout).lines().take(MAX_FILES).map(str::to_string).collect())
}

fn walk(root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![(root.to_path_buf(), 0)];
    while let Some((dir, depth)) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') || name == "node_modules" || name == "target" {
                continue;
            }
            let path = e.path();
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                if depth < 6 {
                    stack.push((path, depth + 1));
                }
            } else if let Ok(rel) = path.strip_prefix(root) {
                out.push(rel.to_string_lossy().into_owned());
                if out.len() >= MAX_FILES {
                    return out;
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens() {
        assert_eq!(token_at("/co", 3), Some((0, "/co")));
        assert_eq!(token_at("  /co", 5), Some((2, "/co")));
        assert_eq!(token_at("hi /co", 6), None, "a / mid-message is not a command");
        assert_eq!(token_at("look at @src/ma", 15), Some((8, "@src/ma")));
        assert_eq!(token_at("look at @src/ma rest", 15), Some((8, "@src/ma")));
        assert_eq!(token_at("mail me@x", 9), None);
        assert_eq!(token_at("plain", 5), None);
        assert_eq!(token_at("é @a", "é @a".len()), Some((3, "@a")));
    }

    #[test]
    fn ranking() {
        let items = ["code-review", "compact", "review", "context", "simplify"];
        assert_eq!(rank(items.iter().copied(), "co"), ["compact", "context", "code-review"]);
        assert_eq!(rank(items.iter().copied(), "rev"), ["review", "code-review"]);
        assert_eq!(rank(["src/main.rs", "src/web.rs", "README.md"].iter().copied(), "mn"), ["src/main.rs"]);
        assert_eq!(rank(["src/main.rs", "src/"].iter().copied(), "src")[0], "src/");
    }

    #[test]
    fn walks_without_git() {
        let d = std::env::temp_dir().join(format!("awak-cmp-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(d.join("src/deep")).unwrap();
        std::fs::create_dir_all(d.join("node_modules/x")).unwrap();
        std::fs::write(d.join("src/deep/a.rs"), "").unwrap();
        std::fs::write(d.join("node_modules/x/b.js"), "").unwrap();
        let f = files(d.to_str().unwrap());
        assert!(f.contains(&"src/deep/a.rs".to_string()) && f.contains(&"src/".to_string()));
        assert!(!f.iter().any(|p| p.contains("node_modules")));
        std::fs::remove_dir_all(&d).unwrap();
    }
}
