//! Skills: Claude Code's own (`<config>/skills/<name>/SKILL.md` for all
//! projects, `<project>/.claude/skills/<name>/SKILL.md` for one). awak lists
//! them, and turns a chat's work into a new one: the chat drafts SKILL.md
//! and hands it over with `awak skill`; the draft waits on the Skills page
//! until the user saves it (for all projects, or the chat's project) or
//! discards it. Nothing is written into a skills folder without that.
//!
//! "All projects" means every account: a chat moves between accounts (at
//! a cap or limit) and keeps its skills. The one copy is awak's own
//! (`<data>/skills/<name>`), linked into each account's skills folder, so
//! an edit made anywhere is the same for all. awak remembers what
//! it saved (skills-made.json), so the list tells its skills from the ones
//! written by hand and from the ones plugins bring (Claude Code's
//! marketplaces, `<config>/plugins/installed_plugins.json`), which are
//! managed with /plugin and only read here.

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
    /// Its SKILL.md (the first, when several accounts have it).
    pub path: PathBuf,
    pub place: Place,
    /// The accounts that have it (names), for all-projects and plugin skills.
    pub accounts: Vec<String>,
    /// Saved by awak: from which chat, when.
    pub made: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Place {
    /// For all projects: made in awak, or written by hand.
    Everywhere,
    /// Brought by an installed plugin (its "name@marketplace"); read only.
    Plugin(String),
    /// For one project (its folder).
    Project(String),
}

impl Skill {
    /// What starts it in a chat (without "/"): a plugin's is "plugin:name".
    pub fn command(&self) -> String {
        match &self.place {
            Place::Plugin(p) => format!("{}:{}", p.split('@').next().unwrap_or(p), self.name),
            _ => self.name.clone(),
        }
    }

    /// Its heading on the Skills page.
    pub fn group(&self) -> String {
        match &self.place {
            Place::Everywhere if self.made.is_some() => "Made in awak · all projects".into(),
            Place::Everywhere => "Yours · all projects".into(),
            Place::Plugin(p) => format!("From the plugin {p}"),
            Place::Project(p) => p.clone(),
        }
    }
}

/// A skill awak saved: where it wrote it, from which chat, when.
#[derive(Serialize, Deserialize, Clone, Debug)]
struct Made {
    name: String,
    paths: Vec<PathBuf>,
    chat: String,
    at: DateTime<Utc>,
    /// For all projects: the one copy (a folder), linked from every account.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    master: Option<PathBuf>,
}

/// Links each account's skills folder to awak's copy of each skill made for
/// all projects (an account added later gets them too). Returns the links.
fn link_all(app: &Shared, name: &str, master: &Path) -> anyhow::Result<Vec<PathBuf>> {
    let mut links = vec![];
    let mut seen = vec![];
    for a in app.accounts() {
        let skills = config_dir(app, Some(&a.id)).join("skills");
        if seen.contains(&skills) {
            continue;
        }
        seen.push(skills.clone());
        let link = skills.join(name);
        if std::fs::read_link(&link).is_ok_and(|t| t == master) {
            links.push(link.join("SKILL.md"));
            continue;
        }
        std::fs::create_dir_all(&skills)?;
        // What was there (an older copy of this skill) gives way: saving
        // said it replaces it.
        match std::fs::symlink_metadata(&link) {
            Ok(m) if m.is_dir() => std::fs::remove_dir_all(&link)?,
            Ok(_) => std::fs::remove_file(&link)?,
            Err(_) => {}
        }
        std::os::unix::fs::symlink(master, &link)?;
        links.push(link.join("SKILL.md"));
    }
    Ok(links)
}

/// Accounts added since a skill was made get its link.
fn link_new_accounts(app: &Shared) {
    let mut m = made(app);
    let mut changed = false;
    for x in m.iter_mut() {
        let Some(master) = x.master.clone().filter(|p| p.is_dir()) else { continue };
        if let Ok(links) = link_all(app, &x.name, &master)
            && links != x.paths
        {
            x.paths = links;
            changed = true;
        }
    }
    if changed {
        let _ = save_made(app, &m);
    }
}

fn made_path(app: &Shared) -> PathBuf {
    app.data.join("skills-made.json")
}

fn made(app: &Shared) -> Vec<Made> {
    std::fs::read_to_string(made_path(app)).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

fn save_made(app: &Shared, list: &[Made]) -> anyhow::Result<()> {
    std::fs::write(made_path(app), serde_json::to_string_pretty(list)?)?;
    Ok(())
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
pub(crate) fn valid_name(n: &str) -> bool {
    !n.is_empty() && n.len() <= 64 && n.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-') && !n.starts_with('-') && !n.ends_with('-')
}

/// Something in the text that looks like a credential.
pub(crate) fn secret_in(text: &str) -> Option<&'static str> {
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
    app.notify(Some(&w.id), format!("Skill drafted: {name}"), "Open Knowledge → Skills in the sidebar to save it or discard it.".into());
    Ok(format!(
        "Handed to the user: the skill \"{name}\" waits on awak's Skills page, to be saved for all projects or for {} (or discarded).{}",
        w.cwd,
        if there.is_empty() { String::new() } else { " A skill with that name exists already; saving replaces it.".into() }
    ))
}



/// An account's Claude config folder (`~/.claude` for the default).
fn config_dir(app: &Shared, account: Option<&str>) -> PathBuf {
    match app.account(account) {
        Some(a) if !a.config_dir.trim().is_empty() => PathBuf::from(crate::ops::expand(a.config_dir.trim())),
        // Tests keep away from this machine's own ~/.claude.
        _ if cfg!(test) => app.data.join("default-claude"),
        _ => crate::privacy::home().join(".claude"),
    }
}

/// Saves a draft as a skill (in every account's folder, for all projects);
/// returns its first SKILL.md.
pub fn save(app: &Shared, id: &str, everywhere: bool) -> anyhow::Result<PathBuf> {
    let mut list = drafts(app);
    let i = list.iter().position(|d| d.id == id).ok_or_else(|| anyhow!("that draft is gone"))?;
    let d = &list[i];
    let (paths, master) = if everywhere {
        // One copy, awak's, linked into every account.
        let master = app.data.join("skills").join(&d.name);
        std::fs::create_dir_all(&master)?;
        std::fs::write(master.join("SKILL.md"), &d.text)?;
        (link_all(app, &d.name, &master)?, Some(master))
    } else {
        if d.cwd.is_empty() || !Path::new(&d.cwd).is_dir() {
            bail!("the chat's folder ({}) is not there any more", d.cwd);
        }
        let dir = Path::new(&d.cwd).join(".claude").join("skills").join(&d.name);
        std::fs::create_dir_all(&dir)?;
        std::fs::write(dir.join("SKILL.md"), &d.text)?;
        (vec![dir.join("SKILL.md")], None)
    };
    let mut paths = paths;
    let d = list.remove(i);
    let mut m = made(app);
    m.retain(|x| !x.paths.iter().any(|p| paths.contains(p)) && (master.is_none() || x.master != master));
    m.push(Made { name: d.name, paths: paths.clone(), chat: d.chat, at: Utc::now(), master });
    save_made(app, &m)?;
    save_drafts(app, &list)?;
    Ok(paths.remove(0))
}

pub fn discard(app: &Shared, id: &str) -> anyhow::Result<()> {
    let mut list = drafts(app);
    list.retain(|d| d.id != id);
    save_drafts(app, &list)
}

/// The skills in one skills folder: (name, description, SKILL.md).
fn scan(dir: &Path) -> Vec<(String, String, PathBuf)> {
    let Ok(rd) = std::fs::read_dir(dir) else { return vec![] };
    let mut out: Vec<(String, String, PathBuf)> = rd
        .flatten()
        .filter_map(|e| {
            let file = e.path().join("SKILL.md");
            let text = std::fs::read_to_string(&file).ok()?;
            let (name, description) = front(&text);
            let name = if name.is_empty() { e.file_name().to_string_lossy().into_owned() } else { name };
            Some((name, description, file))
        })
        .collect();
    out.sort();
    out
}

/// The plugins installed on an account: ("name@marketplace", their folder).
fn installed_plugins(config: &Path) -> Vec<(String, PathBuf)> {
    let Ok(t) = std::fs::read_to_string(config.join("plugins").join("installed_plugins.json")) else { return vec![] };
    let v: serde_json::Value = serde_json::from_str(&t).unwrap_or_default();
    let mut out = vec![];
    for (key, installs) in v["plugins"].as_object().into_iter().flatten() {
        for i in installs.as_array().into_iter().flatten() {
            if let Some(p) = i["installPath"].as_str() {
                out.push((key.clone(), PathBuf::from(p)));
            }
        }
    }
    out
}

/// Every skill: made in awak, yours (by hand) and plugins' for all projects,
/// then each chat folder's.
pub fn list(app: &Shared) -> Vec<Skill> {
    link_new_accounts(app);
    let made = made(app);
    let made_of = |p: &Path| made.iter().find(|m| m.paths.iter().any(|x| x == p));
    let when = |m: &Made| format!("from {} · {}", m.chat, m.at.with_timezone(&chrono::Local).format("%d %b %Y"));
    let mut mine: Vec<Skill> = vec![];
    let mut plugins: Vec<Skill> = vec![];
    let mut seen = vec![];
    for a in app.accounts() {
        let config = config_dir(app, Some(&a.id));
        if seen.contains(&config) {
            continue;
        }
        seen.push(config.clone());
        for (name, description, path) in scan(&config.join("skills")) {
            let m = made_of(&path);
            // One line for a skill on several accounts (the same one: awak
            // saved it, or the same text).
            let text = std::fs::read_to_string(&path).unwrap_or_default();
            let same = mine.iter_mut().find(|s| {
                s.name == name && (m.is_some() && s.made.is_some() || std::fs::read_to_string(&s.path).is_ok_and(|t| t == text))
            });
            match same {
                Some(s) => s.accounts.push(a.name.clone()),
                None => mine.push(Skill { name, description, path, place: Place::Everywhere, accounts: vec![a.name.clone()], made: m.map(when) }),
            }
        }
        for (plugin, dir) in installed_plugins(&config) {
            for (name, description, path) in scan(&dir.join("skills")) {
                match plugins.iter_mut().find(|s| s.path == path) {
                    Some(s) => s.accounts.push(a.name.clone()),
                    None => plugins.push(Skill { name, description, path, place: Place::Plugin(plugin.clone()), accounts: vec![a.name.clone()], made: None }),
                }
            }
        }
    }
    // Made in awak first, then yours; plugins by plugin.
    mine.sort_by(|a, b| (a.made.is_none(), &a.name).cmp(&(b.made.is_none(), &b.name)));
    plugins.sort_by(|a, b| (&a.place, &a.name).cmp(&(&b.place, &b.name)));
    let mut out = mine;
    out.extend(plugins);
    let mut cwds: Vec<String> = app.list().into_iter().map(|w| w.cwd).collect();
    cwds.sort();
    cwds.dedup();
    let mut dirs = vec![];
    for cwd in cwds {
        let dir = Path::new(&cwd).join(".claude").join("skills");
        if dirs.contains(&dir) {
            continue;
        }
        for (name, description, path) in scan(&dir) {
            let m = made_of(&path).map(when);
            out.push(Skill { name, description, path, place: Place::Project(cwd.clone()), accounts: vec![], made: m });
        }
        dirs.push(dir);
    }
    out
}

/// Skills named `name` that a chat in `cwd` would see.
fn existing(app: &Shared, name: &str, cwd: &str) -> Vec<Skill> {
    list(app)
        .into_iter()
        .filter(|s| s.name == name && match &s.place {
            Place::Everywhere => true,
            Place::Plugin(_) => false,
            Place::Project(p) => p == cwd,
        })
        .collect()
}

/// A listed skill's SKILL.md.
pub fn read(app: &Shared, path: &Path) -> anyhow::Result<String> {
    let mut known: Vec<PathBuf> = list(app).into_iter().map(|s| s.path).collect();
    known.extend(made(app).into_iter().flat_map(|m| m.paths));
    // The file read is awak's own path for it, not the one asked with.
    let file = known.into_iter().find(|p| p == path).ok_or_else(|| anyhow!("{} is not a skill awak knows", path.display()))?;
    Ok(std::fs::read_to_string(file)?)
}

/// Deletes a skill: awak's from every account it saved it to, one written
/// by hand from its folder (each account that has the same one). A plugin's
/// is removed with the plugin (/plugin in Claude Code).
pub fn delete(app: &Shared, path: &Path) -> anyhow::Result<()> {
    let all = list(app);
    let s = all.iter().find(|s| s.path == path).ok_or_else(|| anyhow!("{} is not a skill awak knows", path.display()))?;
    // From here on, awak's own path for it, not the one asked with.
    let path = s.path.as_path();
    if let Place::Plugin(p) = &s.place {
        bail!("{} comes with the plugin {p}: remove or turn off the plugin with /plugin in Claude Code", s.name);
    }
    let mut m = made(app);
    let mut paths = vec![path.to_path_buf()];
    if let Some(i) = m.iter().position(|x| x.paths.iter().any(|p| p == path)) {
        let x = m.remove(i);
        paths = x.paths;
        save_made(app, &m)?;
        // The links go below; then awak's copy.
        if let Some(master) = x.master {
            for p in &paths {
                if let Some(link) = p.parent() {
                    let _ = std::fs::remove_file(link);
                }
            }
            let _ = std::fs::remove_dir_all(master);
            return Ok(());
        }
    } else if s.place == Place::Everywhere && s.accounts.len() > 1 {
        // The same skill on other accounts: their copies go too.
        let text = std::fs::read_to_string(path).unwrap_or_default();
        for a in app.accounts() {
            let p = config_dir(app, Some(&a.id)).join("skills").join(path.parent().and_then(|d| d.file_name()).unwrap_or_default()).join("SKILL.md");
            if p != path && std::fs::read_to_string(&p).is_ok_and(|t| t == text) {
                paths.push(p);
            }
        }
    }
    for p in paths {
        if let Some(dir) = p.parent().filter(|d| d.join("SKILL.md") == p) {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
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
        assert!(l[0].made.as_deref().is_some_and(|m| m.starts_with("from shop")), "made in awak");
        assert!(delete(&app, Path::new("/etc/passwd")).is_err());
        // A plugin's skills, on an account: listed as the plugin's, not deletable here.
        let cfg = dir.join("cfg-work");
        let plugin = dir.join("cache/acme/jenkins/1.0.0");
        std::fs::create_dir_all(plugin.join("skills/ci-job")).unwrap();
        std::fs::write(plugin.join("skills/ci-job/SKILL.md"), "---\nname: ci-job\ndescription: Reads a failed job.\n---\n").unwrap();
        std::fs::create_dir_all(cfg.join("plugins")).unwrap();
        std::fs::write(cfg.join("plugins/installed_plugins.json"), json!({"version": 2, "plugins": {"jenkins@acme": [{"scope": "user", "installPath": plugin}]}}).to_string()).unwrap();
        app.save_settings(crate::app::Settings { accounts: vec![crate::app::Account { id: "work".into(), name: "work".into(), config_dir: cfg.display().to_string(), agent: Default::default() }], ..Default::default() });
        let p = list(&app).into_iter().find(|s| s.name == "ci-job").unwrap();
        assert_eq!((p.place, p.accounts), (Place::Plugin("jenkins@acme".into()), vec!["work".to_string()]));
        assert!(delete(&app, &plugin.join("skills/ci-job/SKILL.md")).unwrap_err().to_string().contains("/plugin"));
        // For all projects: one copy, linked into every account; listed once.
        propose(&app, "w1", text).unwrap();
        let first = save(&app, &drafts(&app)[0].id, true).unwrap();
        let master = dir.join("data/skills/release-shop");
        let links = [dir.join("data/default-claude/skills/release-shop"), cfg.join("skills/release-shop")];
        assert!(links.iter().all(|l| std::fs::read_link(l).is_ok_and(|t| t == master)), "linked");
        assert_eq!(first, links[0].join("SKILL.md"));
        let all: Vec<Skill> = list(&app).into_iter().filter(|s| s.name == "release-shop" && s.place == Place::Everywhere).collect();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].accounts, ["Default", "work"]);
        // An edit through one account is the others' too.
        std::fs::write(master.join("SKILL.md"), text.replace("Tag it.", "Tag it twice.")).unwrap();
        assert!(std::fs::read_to_string(links[1].join("SKILL.md")).unwrap().contains("twice"));
        // An account added later gets it.
        let cfg2 = dir.join("cfg-gdn");
        let mut st = app.settings();
        st.accounts.push(crate::app::Account { id: "gdn".into(), name: "gdn".into(), config_dir: cfg2.display().to_string(), agent: Default::default() });
        app.save_settings(st);
        assert_eq!(list(&app).into_iter().find(|s| s.name == "release-shop" && s.place == Place::Everywhere).unwrap().accounts, ["Default", "work", "gdn"]);
        // Deleted: every link and the copy.
        delete(&app, &first).unwrap();
        assert!(!master.exists() && links.iter().chain([&cfg2.join("skills/release-shop")]).all(|l| std::fs::symlink_metadata(l).is_err()));
        delete(&app, &file).unwrap();
        assert!(mine().is_empty() && !file.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
