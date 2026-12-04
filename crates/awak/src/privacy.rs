//! Keeps agents out of the folders macOS guards (Desktop, Documents,
//! Downloads, Pictures…). Agents run as awak's children, so anything they
//! read there makes macOS ask the user whether "awak" may: out of the blue,
//! for a search nobody asked for. `awak hook guard` refuses listing,
//! searching or scanning those folders, and searching the whole home
//! folder; one file the user named can still be read, and a workspace that
//! is in such a folder may use it. macOS only (elsewhere nothing asks).

use std::path::{Path, PathBuf};

use serde_json::Value;

/// Folders under the home folder that macOS asks about.
const GUARDED: &[&str] = &["Desktop", "Documents", "Downloads", "Pictures", "Movies", "Music", "Library/Mobile Documents", "Library/Mail", "Library/Messages", "Library/Photos"];
/// Commands that go through a folder's contents.
const SCANNERS: &[&str] = &["find", "fd", "rg", "ag", "grep", "egrep", "du", "tree", "ls", "mdls", "rsync", "tar", "zip", "cp"];

pub fn home() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap_or_default())
}

/// Why a tool call is refused (None: fine).
pub fn guard(tool: &str, input: &Value, cwd: &str, home: &Path) -> Option<String> {
    if !cfg!(target_os = "macos") && !cfg!(test) {
        return None;
    }
    guard_in(tool, input, cwd, home)
}

fn guard_in(tool: &str, input: &Value, cwd: &str, home: &Path) -> Option<String> {
    if home.as_os_str().is_empty() {
        return None;
    }
    let cwd = Path::new(cwd);
    // A guarded folder this one is in (or None), and whether it is open to
    // this workspace (its folder is inside it).
    let guarded = |p: &Path| -> Option<&'static str> {
        GUARDED.iter().copied().find(|g| p.starts_with(home.join(g))).filter(|g| !cwd.starts_with(home.join(g)))
    };
    let path = |s: &str| expand(s.trim_matches(['"', '\'']), home);
    match tool {
        // One file: fine (the user named it); a folder's contents: not.
        "Read" => None,
        "Glob" | "Grep" | "LS" => {
            let p = input["path"].as_str().map(path).unwrap_or_else(|| cwd.to_path_buf());
            let pat = input["pattern"].as_str().unwrap_or("");
            let in_pat = if tool == "Glob" && (pat.starts_with('/') || pat.starts_with('~')) { Some(path(pat)) } else { None };
            for p in [Some(p), in_pat].into_iter().flatten() {
                if let Some(g) = guarded(&p) {
                    return Some(refused(g));
                }
                if p == home && cwd != home {
                    return Some(refused("home"));
                }
            }
            None
        }
        "Bash" => {
            let cmd = input["command"].as_str().unwrap_or("");
            for part in cmd.split(['|', ';', '&', '\n']) {
                let words: Vec<&str> = part.split_whitespace().collect();
                let Some(prog) = words.iter().find(|w| !w.contains('=')).map(|w| w.rsplit('/').next().unwrap_or(w)) else { continue };
                let scans = SCANNERS.contains(&prog);
                for w in &words {
                    let w = w.trim_matches(['"', '\'']);
                    if !(w.starts_with('/') || w.starts_with('~') || w.starts_with("$HOME") || w.starts_with("${HOME}")) {
                        continue;
                    }
                    let p = path(w);
                    if let Some(g) = guarded(&p) {
                        // A file named there: fine; the folder itself, or a scan: not.
                        if scans || p.is_dir() || !p.exists() && GUARDED.iter().any(|x| p == home.join(x)) {
                            return Some(refused(g));
                        }
                    } else if scans && (p == home || p == Path::new("/") || p == Path::new("/Users")) && cwd != home {
                        return Some(refused("home"));
                    }
                }
            }
            None
        }
        _ => None,
    }
}

/// ~, $HOME and ${HOME} as the home folder.
fn expand(s: &str, home: &Path) -> PathBuf {
    let h = home.display().to_string();
    for pre in ["${HOME}", "$HOME", "~"] {
        if let Some(rest) = s.strip_prefix(pre)
            && (rest.is_empty() || rest.starts_with('/'))
        {
            return PathBuf::from(format!("{h}{rest}"));
        }
    }
    PathBuf::from(s)
}

fn refused(what: &str) -> String {
    let place = if what == "home" { "searches the whole home folder, including".to_string() } else { format!("goes through the user's {what} folder, one of") };
    format!(
        "Blocked: this {place} the folders macOS protects, so macOS would ask the user to let awak in, for a search they \
did not ask for. Work in this workspace's folder. If you need a file from there, ask the user for its exact path (one \
named file can be read), or to put it in the workspace."
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn keeps_agents_out_of_the_folders_macos_asks_about() {
        let home = Path::new("/Users/me");
        let ws = "/Users/me/projects/shop";
        let bash = |c: &str| guard_in("Bash", &json!({"command": c}), ws, home);
        assert!(bash("find ~ -name '*.json'").is_some(), "the whole home folder");
        assert!(bash("grep -r token $HOME").is_some());
        assert!(bash("ls ~/Desktop").is_some(), "a guarded folder's contents");
        assert!(bash("find /Users/me/Documents -name x").is_some());
        assert!(bash("rg TODO ~/Downloads/stuff").is_some());
        assert!(bash("cat ~/Desktop/report.txt").is_none(), "one file the user named");
        assert!(bash("ls ~/projects && git status").is_none());
        assert!(bash("find . -name '*.rs'").is_none());
        assert!(bash("cp ~/projects/a.txt /tmp/").is_none());
        let tool = |t: &str, i: serde_json::Value| guard_in(t, &i, ws, home);
        assert!(tool("Glob", json!({"pattern": "**/*.pdf", "path": "/Users/me/Desktop"})).is_some());
        assert!(tool("Glob", json!({"pattern": "~/Documents/**/*.md"})).is_some());
        assert!(tool("Grep", json!({"pattern": "secret", "path": "/Users/me"})).is_some(), "all of home");
        assert!(tool("Grep", json!({"pattern": "fn main"})).is_none(), "the workspace");
        assert!(tool("Read", json!({"file_path": "/Users/me/Downloads/invoice.pdf"})).is_none());
        // A workspace inside Documents may use Documents.
        assert!(guard_in("Glob", &json!({"pattern": "*.md", "path": "/Users/me/Documents/notes"}), "/Users/me/Documents/notes", home).is_none());
        assert!(guard_in("Bash", &json!({"command": "ls ~/Desktop"}), "/Users/me/Documents/notes", home).is_some(), "but not Desktop");
    }
}
