//! Skills: Claude Code's own (`<config>/skills/<name>/SKILL.md` for all
//! projects, `<project>/.claude/skills/<name>/SKILL.md` for one). awak lists
//! them, and turns a chat's work into a new one: the chat drafts SKILL.md
//! and hands it over with `awak skill`; the draft waits on the Skills page
//! until the user saves it (for all projects, or the chat's project) or
//! discards it. Nothing is written into a skills folder without that.

use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::app::Shared;

/// A skill found on disk.
#[derive(Clone, Debug, PartialEq)]
pub struct Skill {
    pub name: String,
    pub description: String,
    /// Its SKILL.md.
    pub path: PathBuf,
    pub place: Place,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Place {
    /// For all projects, in an account's config folder (its name).
    Everywhere(String),
    /// For one project (its folder).
    Project(String),
}

/// A skill a chat drafted, waiting for the user.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Draft {
    pub id: String,
    pub name: String,
    pub description: String,
    /// The whole SKILL.md.
    pub text: String,
    /// The chat that drafted it (its id), and that chat's folder.
    pub workspace: String,
    #[serde(default)]
    pub chat: String,
    #[serde(default)]
    pub cwd: String,
    pub at: DateTime<Utc>,
}

/// What a chat is asked when the user makes a skill of it.
pub const ASK: &str = "Turn what we did in this chat into a reusable Claude Code skill, so next time it is done right the first time.

Write a SKILL.md:
- Frontmatter: `name` (lowercase words joined by hyphens, at most 64 characters) and `description` (one or two sentences: what it does and when to use it; this decides when the skill is picked, so name the situations and words that call for it).
- Then `## When to use`, `## Steps` (numbered, with the exact commands, files and settings that worked), `## Pitfalls` (what went wrong in this chat and what fixed it) and `## Check` (how to tell it worked).
- Keep what applies next time; leave out this chat's one-off details (ids, dates, branch names) or make them placeholders like <branch>. Never put passwords, tokens or keys in it.

Do not write it into a skills folder yourself. Save it to a file in a temporary folder and run `awak skill --file <that file>`: awak shows it to me to save or discard. Then tell me in one line what the skill covers.";

fn drafts_path(app: &Shared) -> PathBuf {
    app.data.join("skill-drafts.json")
}

pub fn drafts(app: &Shared) -> Vec<Draft> {
    std::fs::read_to_string(drafts_path(app)).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

fn save_drafts(app: &Shared, list: &[Draft]) -> anyhow::Result<()> {
    let tmp = drafts_path(app).with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_string_pretty(list)?)?;
    std::fs::rename(tmp, drafts_path(app))?;
    app.emit(crate::app::Out::Skills { drafts: list.to_vec() });
    Ok(())
}

/// `name` and `description` from SKILL.md's frontmatter.
pub fn front(text: &str) -> (String, String) {
    let mut name = String::new();
    let mut description = String::new();
    let mut lines = text.trim_start().lines();
    if lines.next().map(str::trim) != Some("---") {
        return (name, description);
    }
    let mut key = "";
    for l in lines {
        if l.trim() == "---" {
            break;
        }
        // A folded or multi-line description goes on below its key.
        if (l.starts_with(' ') || l.starts_with('\t')) && key == "description" {
            if !description.is_empty() {
                description.push(' ');
            }
            description.push_str(l.trim());
            continue;
        }
        let Some((k, v)) = l.split_once(':') else { continue };
        key = k.trim();
        let v = v.trim().trim_matches(|c| c == '"' || c == '\'');
        let v = if v == ">" || v == "|" || v == ">-" || v == "|-" { "" } else { v };
        match key {
            "name" => name = v.to_string(),
            "description" => description = v.to_string(),
            _ => {}
        }
    }
    (name, description)
}

/// A name Claude Code takes: lowercase letters, digits and hyphens.
fn valid_name(n: &str) -> bool {
    !n.is_empty() && n.len() <= 64 && n.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-') && !n.starts_with('-') && !n.ends_with('-')
}

/// Something in the text that looks like a credential.
fn secret_in(text: &str) -> Option<&'static str> {
    const MARKS: &[(&str, &str)] = &[
        ("ghp_", "a GitHub token"),
        ("github_pat_", "a GitHub token"),
        ("gho_", "a GitHub token"),
        ("xoxb-", "a Slack token"),
        ("xoxp-", "a Slack token"),
        ("sk-ant-", "an Anthropic key"),
        ("AKIA", "an AWS key"),
        ("-----BEGIN", "a private key"),
        ("glpat-", "a GitLab token"),
    ];
    MARKS.iter().find(|(m, _)| text.contains(m)).map(|(_, what)| *what)
}

/// A chat hands over a drafted SKILL.md (`awak skill`).
pub fn propose(app: &Shared, key: &str, text: &str) -> anyhow::Result<String> {
    let w = app.resolve(key).ok_or_else(|| anyhow!("no workspace named {key}"))?;
    let text = text.trim();
    let (name, description) = front(text);
    if !valid_name(&name) {
        bail!("SKILL.md needs frontmatter with a `name`: lowercase letters, digits and hyphens, at most 64 characters (got {name:?})");
    }
    if description.trim().is_empty() {
        bail!("SKILL.md needs a `description` in its frontmatter: what the skill does and when to use it");
    }
    if let Some(what) = secret_in(text) {
        bail!("the draft seems to hold {what}; take it out (use a placeholder) and hand it over again");
    }
    let mut list = drafts(app);
    // A new draft of the same skill from the same chat takes the old one's place.
    list.retain(|d| !(d.name == name && d.workspace == w.id));
    list.push(Draft {
        id: crate::pagewatch::new_id(),
        name: name.clone(),
        description,
        text: format!("{text}\n"),
        workspace: w.id.clone(),
        chat: w.name.clone(),
        cwd: w.cwd.clone(),
        at: Utc::now(),
    });
    save_drafts(app, &list)?;
    let there = existing(app, &name, &w.cwd);
    app.notify(Some(&w.id), format!("Skill drafted: {name}"), "Open Skills in the sidebar to save it or discard it.".into());
    Ok(format!(
        "Handed to the user: the skill \"{name}\" waits on awak's Skills page, to be saved for all projects or for {} (or discarded).{}",
        w.cwd,
        if there.is_empty() { String::new() } else { " A skill with that name exists already; saving replaces it.".into() }
    ))
}

/// Where a skill folder goes: all projects (the chat's account), or its project.
fn folder_for(app: &Shared, d: &Draft, everywhere: bool) -> anyhow::Result<PathBuf> {
    if everywhere {
        let account = app.get(&d.workspace).and_then(|w| w.account);
        Ok(config_dir(app, account.as_deref()).join("skills").join(&d.name))
    } else {
        if d.cwd.is_empty() || !Path::new(&d.cwd).is_dir() {
            bail!("the chat's folder ({}) is not there any more", d.cwd);
        }
        Ok(Path::new(&d.cwd).join(".claude").join("skills").join(&d.name))
    }
}

/// An account's Claude config folder (`~/.claude` for the default).
fn config_dir(app: &Shared, account: Option<&str>) -> PathBuf {
    match app.account(account) {
        Some(a) if !a.config_dir.trim().is_empty() => PathBuf::from(crate::ops::expand(a.config_dir.trim())),
        _ => crate::privacy::home().join(".claude"),
    }
}

/// Saves a draft as a skill; returns its SKILL.md.
pub fn save(app: &Shared, id: &str, everywhere: bool) -> anyhow::Result<PathBuf> {
    let mut list = drafts(app);
    let i = list.iter().position(|d| d.id == id).ok_or_else(|| anyhow!("that draft is gone"))?;
    let dir = folder_for(app, &list[i], everywhere)?;
    std::fs::create_dir_all(&dir)?;
    let file = dir.join("SKILL.md");
    std::fs::write(&file, &list[i].text)?;
    list.remove(i);
    save_drafts(app, &list)?;
    Ok(file)
}

pub fn discard(app: &Shared, id: &str) -> anyhow::Result<()> {
    let mut list = drafts(app);
    list.retain(|d| d.id != id);
    save_drafts(app, &list)
}

/// The skills in one skills folder.
fn scan(dir: &Path, place: &Place, out: &mut Vec<Skill>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let file = e.path().join("SKILL.md");
        let Ok(text) = std::fs::read_to_string(&file) else { continue };
        let (name, description) = front(&text);
        let name = if name.is_empty() { e.file_name().to_string_lossy().into_owned() } else { name };
        out.push(Skill { name, description, path: file, place: place.clone() });
    }
}

/// Every skill: for all projects (each account's), then each chat folder's.
pub fn list(app: &Shared) -> Vec<Skill> {
    let mut out = Vec::new();
    let mut seen = Vec::new();
    for a in app.accounts() {
        let dir = config_dir(app, Some(&a.id)).join("skills");
        if seen.contains(&dir) {
            continue;
        }
        let at = out.len();
        scan(&dir, &Place::Everywhere(a.name.clone()), &mut out);
        out[at..].sort_by(|a, b| a.name.cmp(&b.name));
        seen.push(dir);
    }
    let mut cwds: Vec<String> = app.list().into_iter().map(|w| w.cwd).collect();
    cwds.sort();
    cwds.dedup();
    for cwd in cwds {
        let dir = Path::new(&cwd).join(".claude").join("skills");
        if seen.contains(&dir) {
            continue;
        }
        let at = out.len();
        scan(&dir, &Place::Project(cwd.clone()), &mut out);
        out[at..].sort_by(|a, b| a.name.cmp(&b.name));
        seen.push(dir);
    }
    out
}

/// Skills named `name` that a chat in `cwd` would see.
fn existing(app: &Shared, name: &str, cwd: &str) -> Vec<Skill> {
    list(app)
        .into_iter()
        .filter(|s| s.name == name && match &s.place {
            Place::Everywhere(_) => true,
            Place::Project(p) => p == cwd,
        })
        .collect()
}

/// A listed skill's SKILL.md.
pub fn read(app: &Shared, path: &Path) -> anyhow::Result<String> {
    if !list(app).iter().any(|s| s.path == path) {
        bail!("{} is not a skill awak knows", path.display());
    }
    Ok(std::fs::read_to_string(path)?)
}

/// Deletes a skill's folder; only one awak lists.
pub fn delete(app: &Shared, path: &Path) -> anyhow::Result<()> {
    if !list(app).iter().any(|s| s.path == path) {
        bail!("{} is not a skill awak knows", path.display());
    }
    let dir = path.parent().ok_or_else(|| anyhow!("no folder"))?;
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn frontmatter_is_read() {
        let t = "---\nname: deploy-staging\ndescription: \"Deploys the staging server. Use when asked to deploy staging.\"\n---\n\n## Steps\n";
        assert_eq!(front(t), ("deploy-staging".into(), "Deploys the staging server. Use when asked to deploy staging.".into()));
        let folded = "---\nname: x\ndescription: >\n  Two lines\n  of words.\nversion: 1\n---\n";
        assert_eq!(front(folded).1, "Two lines of words.");
        assert_eq!(front("no frontmatter"), (String::new(), String::new()));
        assert!(valid_name("ci-fix-2") && !valid_name("CI Fix") && !valid_name("-x") && !valid_name(""));
    }

    #[test]
    fn a_draft_waits_until_saved() {
        let dir = crate::test_dir().join(format!("awak-skills-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let project = dir.join("shop");
        std::fs::create_dir_all(&project).unwrap();
        let app = std::sync::Arc::new(crate::app::App::load(dir.join("data"), "claude".into(), String::new()).unwrap());
        // The project's skills (the home folder's are this machine's own).
        let mine = || list(&app).into_iter().filter(|s| matches!(s.place, Place::Project(_))).collect::<Vec<_>>();
        let now = Utc::now();
        let w: crate::app::Workspace = serde_json::from_value(json!({"id": "w1", "name": "shop", "cwd": project.display().to_string(), "kind": "chat",
            "permission_mode": "default", "status": "idle", "created_at": now, "updated_at": now})).unwrap();
        app.insert(w);
        let text = "---\nname: release-shop\ndescription: Releases the shop app. Use when asked to release.\n---\n\n## Steps\n1. Tag it.\n";
        assert!(propose(&app, "w1", "## Steps only").is_err(), "no frontmatter");
        assert!(propose(&app, "w1", &text.replace("Tag it.", "Use ghp_abc123")).unwrap_err().to_string().contains("GitHub token"));
        assert!(propose(&app, "w1", text).unwrap().contains("Skills page"));
        // Drafted again: one draft, the newer.
        propose(&app, "w1", &text.replace("Tag it.", "Tag it, then push the tag.")).unwrap();
        let d = drafts(&app);
        assert_eq!(d.len(), 1);
        assert!(d[0].text.contains("push the tag"));
        assert!(mine().is_empty(), "nothing written before it is saved");
        let file = save(&app, &d[0].id, false).unwrap();
        assert_eq!(file, project.join(".claude/skills/release-shop/SKILL.md"));
        assert!(drafts(&app).is_empty());
        let l = mine();
        assert_eq!(l.len(), 1);
        assert_eq!((l[0].name.as_str(), &l[0].place), ("release-shop", &Place::Project(project.display().to_string())));
        assert!(delete(&app, Path::new("/etc/passwd")).is_err());
        delete(&app, &file).unwrap();
        assert!(mine().is_empty() && !file.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
