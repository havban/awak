//! Playbooks: saved multi-step workflows ("release", "upgrade dependencies",
//! "add a feature flag") run on one repository or on many at once.
//!
//! A playbook is a folder, `<data>/playbooks/<name>/`, so it can be read,
//! edited and shared: `playbook.md` (front matter, then one `## ` section
//! per step), `scripts/` (files its steps run) and an optional `SKILL.md`.
//! A step is a prompt for the agent, a command awak runs itself (`@run:`),
//! or both; `@gate` makes it wait for the user's OK; `@model:` runs it on
//! another model.
//!
//! A run makes one crew job per repository, at most `concurrency` at a
//! time, and feeds each job's chat the steps in order (crew.rs asks
//! `begin` for the first and `step_done` after each reply). With a pilot,
//! the first few repositories run alone, then the run waits for the user
//! before the rest. A run's progress (repository × step) and cost per
//! repository are kept in `<data>/playbook-runs.json`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{anyhow, bail};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::app::{Out, Shared, shorten};
use crate::crew::Column;

/// A value the user gives when the playbook runs (`{name}` in its text).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Param {
    pub name: String,
    pub description: String,
    /// Used when the run gives none; empty: the run must give one.
    #[serde(default)]
    pub default: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Step {
    pub title: String,
    /// What the agent is asked; empty for a step awak does alone.
    #[serde(default)]
    pub prompt: String,
    /// A shell command awak runs in the repository first.
    #[serde(default)]
    pub run: Option<String>,
    /// Waits for the user's OK before it starts.
    #[serde(default)]
    pub gate: bool,
    /// Another model for this step.
    #[serde(default)]
    pub model: Option<String>,
}

/// What a playbook learned from (learn.rs): the repositories done by hand,
/// and their average cost, to compare the runs with.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Learned {
    pub from: Vec<String>,
    pub usd: f64,
    pub tokens: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Playbook {
    pub name: String,
    pub description: String,
    /// The text before the first step: context sent with it.
    #[serde(default)]
    pub intro: String,
    #[serde(default)]
    pub params: Vec<Param>,
    pub steps: Vec<Step>,
    /// The model its jobs use; None: the crew worker model.
    #[serde(default)]
    pub model: Option<String>,
    /// The account its jobs use (which also picks the agent); None: the crew member's.
    #[serde(default)]
    pub account: Option<String>,
    #[serde(default)]
    pub concurrency: Option<u8>,
    /// Repositories that run first, before the user says go on with the rest.
    #[serde(default)]
    pub pilot: Option<u8>,
    /// A skill its jobs use (by name).
    #[serde(default)]
    pub skill: Option<String>,
    #[serde(default)]
    pub learned: Option<Learned>,
    /// Repositories still to do (from learning).
    #[serde(default)]
    pub todo: Vec<String>,
    /// From its folder, not its file: the scripts, a SKILL.md, the folder.
    #[serde(default)]
    pub scripts: Vec<String>,
    #[serde(default)]
    pub has_skill: bool,
    #[serde(default)]
    pub dir: String,
}

/// Names filled in by awak in every run.
pub const BUILTIN_PARAMS: [&str; 4] = ["repo", "repo_name", "scripts", "playbook"];

/// `{name}`s in a text (not `{{name}}`, which stays as written).
pub fn refs(text: &str) -> Vec<String> {
    let mut out = vec![];
    let b = text.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'{' && b.get(i + 1) == Some(&b'{') {
            i += 2;
            continue;
        }
        if b[i] == b'{'
            && let Some(end) = text[i + 1..].find('}')
        {
            let name = &text[i + 1..i + 1 + end];
            if is_ident(name) && !out.iter().any(|x| x == name) {
                out.push(name.to_string());
            }
        }
        i += 1;
    }
    out
}

fn is_ident(s: &str) -> bool {
    !s.is_empty() && s.len() <= 40 && s.chars().next().is_some_and(|c| c.is_ascii_lowercase() || c == '_') && s.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// Fills in `{name}`s with their values; `{{` and `}}` around a name keep it
/// as written (one brace). In a command (`shell`), values are quoted.
pub fn fill(text: &str, values: &BTreeMap<String, String>, shell: bool) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find('{') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        if let Some(inner) = after.strip_prefix('{')
            && let Some(end) = inner.find("}}")
            && is_ident(&inner[..end])
        {
            out.push('{');
            out.push_str(&inner[..end]);
            out.push('}');
            rest = &inner[end + 2..];
            continue;
        }
        match after.find('}').map(|e| (&after[..e], e)) {
            Some((name, e)) if is_ident(name) && values.contains_key(name) => {
                let v = &values[name];
                if shell { out.push_str(&quote(v)) } else { out.push_str(v) }
                rest = &after[e + 1..];
            }
            _ => {
                out.push('{');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// A value as one shell word.
pub fn quote(v: &str) -> String {
    if !v.is_empty() && v.chars().all(|c| c.is_ascii_alphanumeric() || "-_./:=@+,".contains(c)) {
        return v.to_string();
    }
    format!("'{}'", v.replace('\'', "'\\''"))
}

/// Reads a playbook.md. Every problem found is listed in the error.
pub fn parse(text: &str) -> anyhow::Result<Playbook> {
    let text = text.replace("\r\n", "\n");
    let mut lines = text.lines().peekable();
    let mut p = Playbook::default();
    let mut problems: Vec<String> = vec![];
    if lines.peek().map(|l| l.trim()) != Some("---") {
        bail!("playbook.md starts with front matter: a line ---, then name: and description:, then ---");
    }
    lines.next();
    let mut list_key: Option<String> = None;
    let mut closed = false;
    for l in lines.by_ref() {
        if l.trim() == "---" {
            closed = true;
            break;
        }
        if l.trim().is_empty() || l.trim_start().starts_with('#') {
            continue;
        }
        // A list under a key ("todo:" then "  - /path").
        if let (Some(k), Some(item)) = (&list_key, l.trim_start().strip_prefix("- ")) {
            let item = item.trim().to_string();
            match k.as_str() {
                "todo" => p.todo.push(item),
                "learned_from" => p.learned.get_or_insert_with(Learned::default).from.push(item),
                _ => {}
            }
            continue;
        }
        let Some((k, v)) = l.split_once(':') else {
            problems.push(format!("front matter: \"{}\" is not `key: value`", l.trim()));
            continue;
        };
        let (k, v) = (k.trim(), v.trim().trim_matches('"'));
        list_key = v.is_empty().then(|| k.to_string());
        let num = |v: &str, problems: &mut Vec<String>| -> Option<u8> {
            match v.parse::<u8>() {
                Ok(n) => Some(n),
                Err(_) => {
                    problems.push(format!("front matter: {k} must be a number (got {v:?})"));
                    None
                }
            }
        };
        let opt = |v: &str| Some(v.to_string()).filter(|v| !v.is_empty());
        match k {
            "name" => p.name = v.to_string(),
            "description" => p.description = v.to_string(),
            "model" => p.model = opt(v),
            "account" => p.account = opt(v),
            "skill" => p.skill = opt(v),
            "concurrency" if !v.is_empty() => p.concurrency = num(v, &mut problems),
            "pilot" if !v.is_empty() => p.pilot = num(v, &mut problems),
            "todo" | "learned_from" if v.is_empty() => {}
            "todo" => p.todo.extend(v.split(',').map(|x| x.trim().to_string()).filter(|x| !x.is_empty())),
            "learned_from" => p.learned.get_or_insert_with(Learned::default).from.extend(v.split(',').map(|x| x.trim().to_string()).filter(|x| !x.is_empty())),
            "learned_usd" => p.learned.get_or_insert_with(Learned::default).usd = v.trim_start_matches('$').parse().unwrap_or(0.0),
            "learned_tokens" => p.learned.get_or_insert_with(Learned::default).tokens = v.parse().unwrap_or(0),
            _ if k.starts_with("param.") => {
                let name = k["param.".len()..].trim().to_string();
                let (description, default) = match v.split_once('|') {
                    Some((d, x)) => (d.trim().to_string(), x.trim().to_string()),
                    None => (v.to_string(), String::new()),
                };
                if !is_ident(&name) {
                    problems.push(format!("parameter \"{name}\": use lowercase letters, digits and _ (like flag_name)"));
                } else if BUILTIN_PARAMS.contains(&name.as_str()) {
                    problems.push(format!("parameter \"{name}\" is filled in by awak; pick another name"));
                } else if p.params.iter().any(|x| x.name == name) {
                    problems.push(format!("parameter \"{name}\" is there twice"));
                } else {
                    p.params.push(Param { name, description, default });
                }
            }
            _ => problems.push(format!("front matter: unknown key \"{k}\"")),
        }
    }
    if !closed {
        problems.push("front matter: no closing ---".into());
    }
    // The body: an intro, then a step per "## " heading (not inside ``` fences).
    let mut intro = vec![];
    let mut fence = false;
    let mut cur: Option<(Step, Vec<String>, bool)> = None;
    let finish = |cur: Option<(Step, Vec<String>, bool)>, steps: &mut Vec<Step>| {
        if let Some((mut s, body, _)) = cur {
            s.prompt = body.join("\n").trim().to_string();
            steps.push(s);
        }
    };
    for l in lines {
        if l.trim_start().starts_with("```") {
            fence = !fence;
        }
        if !fence && let Some(h) = l.strip_prefix("## ") {
            finish(cur.take(), &mut p.steps);
            let h = h.trim();
            // "## 2. Bump it": the number is only for reading.
            let title = match h.split_once(". ") {
                Some((n, t)) if n.chars().all(|c| c.is_ascii_digit()) && !n.is_empty() => t.trim(),
                _ => h,
            };
            cur = Some((Step { title: title.to_string(), ..Step::default() }, vec![], true));
            continue;
        }
        match cur.as_mut() {
            None => intro.push(l.to_string()),
            Some((s, body, head)) => {
                // Options: lines starting with @ at the top of a step.
                let t = l.trim();
                if *head && t.starts_with('@') {
                    let (k, v) = t[1..].split_once(':').map(|(k, v)| (k.trim(), v.trim())).unwrap_or((t[1..].trim(), ""));
                    match k {
                        "run" if !v.is_empty() => s.run = Some(v.trim_matches('`').to_string()),
                        "model" if !v.is_empty() => s.model = Some(v.to_string()),
                        "gate" => s.gate = true,
                        _ => problems.push(format!("step \"{}\": unknown option @{k} (use @run: <command>, @model: <model>, @gate)", s.title)),
                    }
                    continue;
                }
                if *head && t.is_empty() {
                    continue;
                }
                *head = false;
                body.push(l.to_string());
            }
        }
    }
    finish(cur, &mut p.steps);
    p.intro = intro.join("\n").trim().to_string();
    if !crate::skills::valid_name(&p.name) {
        problems.push(format!("name: lowercase letters, digits and hyphens, at most 64 characters (got {:?})", p.name));
    }
    if p.description.trim().is_empty() {
        problems.push("description: say what it does and when to use it".into());
    }
    if p.steps.is_empty() {
        problems.push("no steps: add a \"## <step>\" section for each".into());
    }
    let known: Vec<&str> = p.params.iter().map(|x| x.name.as_str()).chain(BUILTIN_PARAMS).collect();
    let mut texts: Vec<(String, &str)> = vec![("the intro".into(), p.intro.as_str())];
    for (i, s) in p.steps.iter().enumerate() {
        if s.title.is_empty() {
            problems.push(format!("step {} has no title", i + 1));
        }
        if s.prompt.is_empty() && s.run.is_none() {
            problems.push(format!("step \"{}\" is empty: give it instructions, an @run: command, or both", s.title));
        }
        texts.push((format!("step \"{}\"", s.title), s.prompt.as_str()));
        if let Some(r) = &s.run {
            texts.push((format!("step \"{}\"'s command", s.title), r.as_str()));
        }
    }
    for (what, t) in texts {
        for r in refs(t) {
            if !known.contains(&r.as_str()) {
                problems.push(format!("{what} uses {{{r}}}, which is not a parameter (add `param.{r}: <what it is>`, or write {{{{{r}}}}} to keep the braces)"));
            }
        }
    }
    if let Some(n) = p.concurrency.filter(|n| *n == 0 || *n > 20) {
        problems.push(format!("concurrency: 1 to 20 (got {n})"));
    }
    if !problems.is_empty() {
        bail!("{}", problems.join("\n"));
    }
    Ok(p)
}

/// A playbook as playbook.md (what `parse` reads back).
pub fn to_markdown(p: &Playbook) -> String {
    let mut s = format!("---\nname: {}\ndescription: {}\n", p.name, p.description.replace('\n', " "));
    for x in &p.params {
        if x.default.is_empty() {
            s.push_str(&format!("param.{}: {}\n", x.name, x.description));
        } else {
            s.push_str(&format!("param.{}: {} | {}\n", x.name, x.description, x.default));
        }
    }
    let mut kv = |k: &str, v: &Option<String>| {
        if let Some(v) = v {
            s.push_str(&format!("{k}: {v}\n"));
        }
    };
    kv("model", &p.model);
    kv("account", &p.account);
    kv("skill", &p.skill);
    kv("concurrency", &p.concurrency.map(|n| n.to_string()));
    kv("pilot", &p.pilot.map(|n| n.to_string()));
    if let Some(l) = &p.learned {
        s.push_str("learned_from:\n");
        for r in &l.from {
            s.push_str(&format!("  - {r}\n"));
        }
        s.push_str(&format!("learned_usd: {:.2}\nlearned_tokens: {}\n", l.usd, l.tokens));
    }
    if !p.todo.is_empty() {
        s.push_str("todo:\n");
        for r in &p.todo {
            s.push_str(&format!("  - {r}\n"));
        }
    }
    s.push_str("---\n");
    if !p.intro.is_empty() {
        s.push_str(&format!("\n{}\n", p.intro));
    }
    for st in &p.steps {
        s.push_str(&format!("\n## {}\n", st.title));
        if let Some(r) = &st.run {
            s.push_str(&format!("@run: {r}\n"));
        }
        if let Some(m) = &st.model {
            s.push_str(&format!("@model: {m}\n"));
        }
        if st.gate {
            s.push_str("@gate\n");
        }
        if !st.prompt.is_empty() {
            s.push_str(&format!("{}\n", st.prompt));
        }
    }
    s
}

// ---------- the playbooks on disk ----------

pub fn dir(data: &Path) -> PathBuf {
    data.join("playbooks")
}

/// The starter playbooks, written the first time the folder is made (so a
/// deleted one stays deleted).
const STARTERS: [&str; 3] = [
    "---
name: release
description: Cuts a release of a repository: checks it is ready, bumps the version, writes the changelog and tags it. Nothing is pushed.
param.version: The new version, e.g. 1.4.0
param.branch: The branch to release from | main
---
Release {version} of {repo_name} from {branch}. Where the repository has its own release notes (RELEASING.md, CONTRIBUTING.md, a release workflow in CI), follow them over these steps.

## Check it is ready
@run: git fetch --quiet; git status --short --branch
Make sure {branch} is checked out, clean and up to date with its remote, and that the build and the tests pass. Report anything that blocks a release; change nothing yet.

## Bump the version
Set the version to {version} everywhere the project keeps it (manifests, lock files, version constants), the way earlier releases did it (`git log -p -1` on the last release commit shows where).

## Write the changelog
Add a {version} section to the changelog from the changes since the last tag (`git log $(git describe --tags --abbrev=0)..HEAD --oneline`), grouped as the file already groups them. Make one if there is none.

## Commit and tag
@gate
Commit the version bump and the changelog as \"Release {version}\", and make an annotated tag v{version}. Do not push: tell me the commands to push the branch and the tag.
",
    "---
name: upgrade-dependencies
description: Upgrades a repository's dependencies (all, or one package), fixes what breaks, and commits on a branch.
param.package: Which dependencies: all, or one package's name | all
---
Upgrade {package} dependencies in {repo_name}, with the package manager the repository already uses (its lock file shows which).

## Find what is outdated
List the outdated dependencies ({package}) with their current and latest versions. Note the major-version jumps and read their changelogs or migration guides.

## Upgrade
Upgrade {package}: first within the ranges the manifest allows, then the major versions one at a time, following their migration notes. Keep the lock file in step.

## Build and test
Run the build, the linters and the tests. Fix what the upgrade broke; when a major version needs too much, leave it on the old version and say why.

## Commit
@gate
Commit on a new branch deps/upgrade-{package} with a message that lists each upgrade (old → new). Do not push.
",
    "---
name: add-feature-flag
description: Adds a feature flag to a repository and puts new or changed behaviour behind it, tested both ways.
param.flag_name: The flag's name, e.g. new_checkout
param.what: What the flag turns on
param.default: Whether it starts on or off | off
---
Add the feature flag {flag_name} to {repo_name}: it turns on {what}, and starts {default}.

## Find how flags are done here
Find how this repository defines and reads feature flags (a flags file, a config service, environment variables). Report the pattern; if there is none, propose the simplest one and say so.

## Add the flag
Add {flag_name}, {default} by default, the way the other flags are added (with its description and owner if they have them).

## Use it
Put {what} behind {flag_name}, so that with the flag off nothing changes.

## Test both ways
Add or update tests for the flag on and off, then run the tests.
",
];

fn seed(data: &Path) {
    let d = dir(data);
    if d.exists() {
        return;
    }
    for t in STARTERS {
        if let Ok(p) = parse(t) {
            let f = d.join(&p.name);
            let _ = std::fs::create_dir_all(&f).and_then(|_| std::fs::write(f.join("playbook.md"), t));
        }
    }
}

/// A playbook's folder, filled in on what it has.
fn read_dir_of(f: &Path) -> anyhow::Result<Playbook> {
    let text = std::fs::read_to_string(f.join("playbook.md"))?;
    let mut p = parse(&text)?;
    p.scripts = std::fs::read_dir(f.join("scripts"))
        .map(|rd| rd.flatten().filter(|e| e.path().is_file()).map(|e| e.file_name().to_string_lossy().into_owned()).collect())
        .unwrap_or_default();
    p.scripts.sort();
    p.has_skill = f.join("SKILL.md").is_file();
    p.dir = f.display().to_string();
    Ok(p)
}

/// Every playbook that reads well, by name; the ones with problems after,
/// as (folder name, problem).
pub fn list_all(data: &Path) -> (Vec<Playbook>, Vec<(String, String)>) {
    seed(data);
    let mut ok = vec![];
    let mut bad = vec![];
    for e in std::fs::read_dir(dir(data)).into_iter().flatten().flatten() {
        if !e.path().join("playbook.md").is_file() {
            continue;
        }
        match read_dir_of(&e.path()) {
            Ok(p) => ok.push(p),
            Err(err) => bad.push((e.file_name().to_string_lossy().into_owned(), err.to_string())),
        }
    }
    ok.sort_by(|a, b| a.name.cmp(&b.name));
    bad.sort();
    (ok, bad)
}

pub fn load(data: &Path, name: &str) -> anyhow::Result<Playbook> {
    if !crate::skills::valid_name(name) {
        bail!("no playbook named {name}");
    }
    seed(data);
    let f = dir(data).join(name);
    if !f.join("playbook.md").is_file() {
        bail!("no playbook named {name} (`awak playbook list` shows them)");
    }
    read_dir_of(&f)
}

/// The text of a playbook's file (for the editor).
pub fn text(data: &Path, name: &str) -> anyhow::Result<String> {
    load(data, name)?;
    Ok(std::fs::read_to_string(dir(data).join(name).join("playbook.md"))?)
}

/// Saves a playbook.md (new, or `previous` edited: renamed, its folder
/// moves with its scripts).
pub fn save(data: &Path, text: &str, previous: Option<&str>) -> anyhow::Result<Playbook> {
    let p = parse(text)?;
    if let Some(what) = crate::skills::secret_in(text) {
        bail!("the playbook seems to hold {what}; use a parameter or an environment variable instead");
    }
    seed(data);
    let to = dir(data).join(&p.name);
    match previous.filter(|x| *x != p.name) {
        Some(old) => {
            if to.exists() {
                bail!("there is already a playbook named {}", p.name);
            }
            let from = dir(data).join(old);
            if crate::skills::valid_name(old) && from.is_dir() {
                std::fs::rename(from, &to)?;
            }
        }
        None if previous.is_none() && to.join("playbook.md").exists() => bail!("there is already a playbook named {}", p.name),
        None => {}
    }
    std::fs::create_dir_all(&to)?;
    let mut text = text.replace("\r\n", "\n");
    if !text.ends_with('\n') {
        text.push('\n');
    }
    std::fs::write(to.join("playbook.md"), text)?;
    read_dir_of(&to)
}

pub fn delete(data: &Path, name: &str) -> anyhow::Result<()> {
    load(data, name)?;
    std::fs::remove_dir_all(dir(data).join(name))?;
    Ok(())
}

/// Writes a playbook (its folder: playbook.md, scripts, SKILL.md) to a
/// .tar.gz to share.
pub fn export(data: &Path, name: &str, to: &Path) -> anyhow::Result<PathBuf> {
    let p = load(data, name)?;
    let file = if to.is_dir() { to.join(format!("{name}.playbook.tar.gz")) } else { to.to_path_buf() };
    let gz = flate2::write::GzEncoder::new(std::fs::File::create(&file)?, flate2::Compression::default());
    let mut tar = tar::Builder::new(gz);
    let src = PathBuf::from(&p.dir);
    tar.append_path_with_name(src.join("playbook.md"), "playbook.md")?;
    if p.has_skill {
        tar.append_path_with_name(src.join("SKILL.md"), "SKILL.md")?;
    }
    for s in &p.scripts {
        tar.append_path_with_name(src.join("scripts").join(s), format!("scripts/{s}"))?;
    }
    tar.into_inner()?.finish()?;
    Ok(file)
}

/// A file name a script may have: no folders, nothing hidden.
pub fn plain_name(n: &str) -> bool {
    !n.is_empty() && n.len() <= 80 && !n.starts_with('.') && n.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
}

/// The files of a playbook to import: from a folder, a playbook.md, or a
/// .tar.gz made by `export`. Only playbook.md, SKILL.md and scripts/<name>.
pub fn read_bundle(from: &Path) -> anyhow::Result<Vec<(String, Vec<u8>)>> {
    const MAX: u64 = 2 * 1024 * 1024;
    let mut files = vec![];
    if from.is_dir() {
        for n in ["playbook.md", "SKILL.md"] {
            if let Ok(b) = std::fs::read(from.join(n)) {
                files.push((n.to_string(), b));
            }
        }
        for e in std::fs::read_dir(from.join("scripts")).into_iter().flatten().flatten() {
            let n = e.file_name().to_string_lossy().into_owned();
            if plain_name(&n) && e.path().is_file() && e.metadata().map(|m| m.len()).unwrap_or(MAX) < MAX {
                files.push((format!("scripts/{n}"), std::fs::read(e.path())?));
            }
        }
    } else if from.extension().is_some_and(|e| e == "md") {
        files.push(("playbook.md".into(), std::fs::read(from)?));
    } else {
        let gz = flate2::read::GzDecoder::new(std::fs::File::open(from)?);
        let mut tar = tar::Archive::new(gz);
        for e in tar.entries()? {
            let mut e = e?;
            if !e.header().entry_type().is_file() || e.size() > MAX {
                continue;
            }
            let path = e.path()?.to_string_lossy().into_owned();
            let ok = path == "playbook.md" || path == "SKILL.md" || path.strip_prefix("scripts/").is_some_and(plain_name);
            if ok {
                let mut b = vec![];
                std::io::Read::read_to_end(&mut e, &mut b)?;
                files.push((path, b));
            }
        }
    }
    if !files.iter().any(|(n, _)| n == "playbook.md") {
        bail!("{} has no playbook.md", from.display());
    }
    Ok(files)
}

/// Writes a playbook's files into its folder (replacing one of that name
/// when `replace`).
pub fn write_bundle(data: &Path, files: &[(String, Vec<u8>)], replace: bool) -> anyhow::Result<Playbook> {
    let md = files.iter().find(|(n, _)| n == "playbook.md").map(|(_, b)| String::from_utf8_lossy(b).into_owned()).unwrap_or_default();
    let p = parse(&md)?;
    for (n, b) in files {
        if let Some(what) = crate::skills::secret_in(&String::from_utf8_lossy(b)) {
            bail!("{n} seems to hold {what}; take it out first");
        }
    }
    seed(data);
    let to = dir(data).join(&p.name);
    if to.exists() {
        if !replace {
            bail!("there is already a playbook named {} (import it with --replace to overwrite it)", p.name);
        }
        std::fs::remove_dir_all(&to)?;
    }
    std::fs::create_dir_all(to.join("scripts"))?;
    for (n, b) in files {
        let f = to.join(n);
        std::fs::write(&f, b)?;
        if n.starts_with("scripts/") {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o755))?;
        }
    }
    read_dir_of(&to)
}

pub fn import(data: &Path, from: &Path, replace: bool) -> anyhow::Result<Playbook> {
    write_bundle(data, &read_bundle(from)?, replace)
}

// ---------- runs ----------

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "lowercase")]
pub enum LaneState {
    /// Waiting its turn (concurrency, or the pilot).
    #[default]
    Queued,
    Running,
    /// Waiting for the user's OK before a step.
    Gate,
    Done,
    Failed,
    Stopped,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "lowercase")]
pub enum StepState {
    #[default]
    Pending,
    Running,
    Done,
    /// Done by awak's command alone, no agent turn.
    Scripted,
    Failed,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct StepLog {
    pub state: StepState,
    /// What awak's command printed (its end).
    #[serde(default)]
    pub output: String,
    /// The agent's reply (shortened).
    #[serde(default)]
    pub reply: String,
    /// What the step cost (the chat's tokens and API price meanwhile).
    #[serde(default)]
    pub usd: f64,
    #[serde(default)]
    pub tokens: u64,
}

/// One repository of a run.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Lane {
    pub repo: String,
    #[serde(default)]
    pub job: Option<String>,
    /// The step to do next.
    #[serde(default)]
    pub step: usize,
    #[serde(default)]
    pub state: LaneState,
    pub steps: Vec<StepLog>,
    /// Steps whose gate the user OK'd.
    #[serde(default)]
    pub approved: Vec<usize>,
    /// The playbook's intro was sent (with the first step for the agent).
    #[serde(default)]
    pub told: bool,
    /// Its cost when it ended (the chat may be deleted later).
    #[serde(default)]
    pub usd: f64,
    #[serde(default)]
    pub tokens: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Run {
    pub id: String,
    pub playbook: Playbook,
    pub params: BTreeMap<String, String>,
    /// The crew member whose board gets the jobs; None: the least busy, per job.
    #[serde(default)]
    pub crew: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub account: Option<String>,
    pub concurrency: u8,
    /// The first this many repositories run alone; the rest wait for `pilot_ok`.
    #[serde(default)]
    pub pilot: u8,
    #[serde(default)]
    pub pilot_ok: bool,
    /// The user was told the pilot is done.
    #[serde(default)]
    pub pilot_told: bool,
    #[serde(default)]
    pub stopped: bool,
    pub lanes: Vec<Lane>,
    pub created_at: DateTime<Utc>,
}

impl Run {
    pub fn done(&self) -> bool {
        self.lanes.iter().all(|l| matches!(l.state, LaneState::Done | LaneState::Failed | LaneState::Stopped))
    }

    /// The pilot is done and the rest waits for the user.
    pub fn pilot_waiting(&self) -> bool {
        !self.stopped
            && self.pilot > 0
            && !self.pilot_ok
            && self.lanes.iter().any(|l| l.state == LaneState::Queued)
            && self.lanes.iter().filter(|l| l.state != LaneState::Queued).all(|l| matches!(l.state, LaneState::Done | LaneState::Failed | LaneState::Stopped))
    }

    /// "3 done · 1 running · 1 waits for you · 25 to go".
    pub fn summary(&self) -> String {
        let n = |s: LaneState| self.lanes.iter().filter(|l| l.state == s).count();
        let mut parts = vec![];
        for (s, what) in [
            (LaneState::Done, "done"),
            (LaneState::Running, "running"),
            (LaneState::Gate, "wait for your OK"),
            (LaneState::Failed, "failed"),
            (LaneState::Stopped, "stopped"),
            (LaneState::Queued, "to go"),
        ] {
            let k = n(s);
            if k > 0 {
                parts.push(format!("{k} {}", if s == LaneState::Gate && k == 1 { "waits for your OK" } else { what }));
            }
        }
        parts.join(" · ")
    }
}

/// What a run is started with.
#[derive(Deserialize, Clone, Debug, Default)]
pub struct RunAsk {
    pub playbook: String,
    pub repos: Vec<String>,
    #[serde(default)]
    pub params: BTreeMap<String, String>,
    #[serde(default)]
    pub crew: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub account: Option<String>,
    #[serde(default)]
    pub concurrency: Option<u8>,
    #[serde(default)]
    pub pilot: Option<u8>,
}

pub fn runs(app: &Shared) -> Vec<Run> {
    app.playbook_runs.lock().unwrap().clone()
}

pub fn get_run(app: &Shared, id: &str) -> Option<Run> {
    app.playbook_runs.lock().unwrap().iter().find(|r| r.id == id || (id.len() >= 4 && r.id.starts_with(id))).cloned()
}

/// Saves the runs and tells the views.
pub fn changed(app: &Shared) {
    let list = runs(app);
    crate::app::write_json(&app.data.join("playbook-runs.json"), &list);
    app.emit(Out::Playbooks { runs: list, drafts: crate::learn::drafts(app), suggestions: crate::learn::suggestions(app) });
}

fn update_run<T>(app: &Shared, id: &str, f: impl FnOnce(&mut Run) -> T) -> Option<T> {
    let r = {
        let mut list = app.playbook_runs.lock().unwrap();
        let run = list.iter_mut().find(|r| r.id == id)?;
        f(run)
    };
    changed(app);
    Some(r)
}

/// Starts a playbook on repositories: one job each, `concurrency` at a time.
pub fn start(app: &Shared, ask: RunAsk) -> anyhow::Result<Run> {
    let p = load(&app.data, &ask.playbook)?;
    let mut params = BTreeMap::new();
    let mut missing = vec![];
    for x in &p.params {
        match ask.params.get(&x.name).map(|v| v.trim()).filter(|v| !v.is_empty()) {
            Some(v) => {
                params.insert(x.name.clone(), v.to_string());
            }
            None if !x.default.is_empty() => {
                params.insert(x.name.clone(), x.default.clone());
            }
            None => missing.push(format!("{} ({})", x.name, x.description)),
        }
    }
    if !missing.is_empty() {
        bail!("give a value for {}: --param name=value", missing.join(", "));
    }
    if let Some(k) = ask.params.keys().find(|k| !p.params.iter().any(|x| &x.name == *k)) {
        bail!("{} has no parameter {k}", p.name);
    }
    let mut repos: Vec<String> = vec![];
    for r in &ask.repos {
        let d = std::fs::canonicalize(crate::ops::expand(r.trim())).map_err(|e| anyhow!("{r}: {e}"))?;
        if !d.is_dir() {
            bail!("{} is not a folder", d.display());
        }
        let d = d.display().to_string();
        if !repos.contains(&d) {
            repos.push(d);
        }
    }
    if repos.is_empty() {
        bail!("name at least one repository (--repo <folder>)");
    }
    let crew = match ask.crew.as_deref().map(str::trim).filter(|c| !c.is_empty()) {
        Some(c) => Some(crate::crew::resolve(app, c).filter(|c| c.active()).ok_or_else(|| anyhow!("no crew member named {c}"))?.id),
        None => {
            crate::crew::least_busy(app).ok_or_else(|| anyhow!("a playbook runs as crew jobs, and there is no crew yet: hire a crew member first"))?;
            None
        }
    };
    let blank = |v: Option<String>| v.map(|m| m.trim().to_string()).filter(|m| !m.is_empty());
    let concurrency = ask.concurrency.or(p.concurrency).unwrap_or_else(|| app.settings().crew_max_subagents.max(1)).clamp(1, 20);
    let n = p.steps.len();
    let run = Run {
        id: uuid::Uuid::new_v4().simple().to_string()[..8].to_string(),
        params,
        crew,
        model: blank(ask.model).or_else(|| p.model.clone()),
        account: blank(ask.account).or_else(|| p.account.clone()),
        concurrency,
        pilot: ask.pilot.or(p.pilot).unwrap_or(0).min(repos.len() as u8),
        pilot_ok: false,
        pilot_told: false,
        stopped: false,
        lanes: repos.into_iter().map(|repo| Lane { repo, steps: vec![StepLog::default(); n], ..Lane::default() }).collect(),
        created_at: Utc::now(),
        playbook: p,
    };
    app.playbook_runs.lock().unwrap().push(run.clone());
    changed(app);
    pump(app, &run.id);
    Ok(get_run(app, &run.id).unwrap_or(run))
}

/// Starts queued repositories while the run has room (and the pilot allows).
pub fn pump(app: &Shared, id: &str) {
    let starts: Vec<(usize, Run)> = {
        let list = app.playbook_runs.lock().unwrap();
        let Some(run) = list.iter().find(|r| r.id == id) else { return };
        if run.stopped {
            return;
        }
        let active = run.lanes.iter().filter(|l| matches!(l.state, LaneState::Running | LaneState::Gate)).count();
        let started = run.lanes.iter().filter(|l| l.state != LaneState::Queued).count();
        let room = (run.concurrency as usize).saturating_sub(active);
        let pilot_room = if run.pilot == 0 || run.pilot_ok { usize::MAX } else { (run.pilot as usize).saturating_sub(started) };
        run.lanes.iter().enumerate().filter(|(_, l)| l.state == LaneState::Queued).take(room.min(pilot_room)).map(|(i, _)| (i, run.clone())).collect()
    };
    for (i, run) in starts {
        let repo = run.lanes[i].repo.clone();
        let name = Path::new(&repo).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| repo.clone());
        let crew = run.crew.clone().or_else(|| crate::crew::least_busy(app).map(|c| c.id));
        let steps: Vec<String> = run.playbook.steps.iter().enumerate().map(|(k, s)| format!("{}. {}", k + 1, s.title)).collect();
        let prompt = format!("Playbook \"{}\" in {repo}: {}\n\nSteps:\n{}", run.playbook.name, run.playbook.description, steps.join("\n"));
        update_run(app, id, |r| r.lanes[i].state = LaneState::Running);
        let made = crew.ok_or_else(|| anyhow!("no crew member to do it")).and_then(|c| {
            crate::crew::add_job_with(
                app,
                &c,
                &format!("{} · {name}", run.playbook.name),
                &prompt,
                crate::crew::JobExtra { account: run.account.clone(), jira: Some(String::new()), cwd: Some(repo.clone()), model: run.model.clone(), effort: None, run: Some(format!("{id}/{i}")), budget: None, worktree: None },
            )
        });
        match made {
            Ok(j) => {
                update_run(app, id, |r| r.lanes[i].job = Some(j.id.clone()));
            }
            Err(e) => {
                update_run(app, id, |r| {
                    r.lanes[i].state = LaneState::Failed;
                    if let Some(s) = r.lanes[i].steps.first_mut() {
                        s.state = StepState::Failed;
                        s.output = format!("Could not start: {e}");
                    }
                });
            }
        }
    }
    // The pilot is done: the user decides about the rest.
    let tell = update_run(app, id, |r| {
        let tell = r.pilot_waiting() && !r.pilot_told;
        if tell {
            r.pilot_told = true;
        }
        tell.then(|| (r.playbook.name.clone(), r.lanes.iter().filter(|l| l.state == LaneState::Queued).count()))
    })
    .flatten();
    if let Some((name, left)) = tell {
        app.notify_urgent(None, format!("Playbook {name}: the pilot is done"), format!("Check its repositories, then run the other {left} (Knowledge → Playbooks)."));
    }
}

/// The run and repository a job is (from its `run`: "<run>/<lane>").
fn lane_of(app: &Shared, job: &str) -> Option<(String, usize)> {
    let r = app.jobs.lock().unwrap().iter().find(|j| j.id == job)?.run.clone()?;
    let (run, lane) = r.split_once('/')?;
    Some((run.to_string(), lane.parse().ok()?))
}

/// What to do next in a repository.
enum Action {
    /// Send this to the job's chat (on this model, if one is named).
    Deliver(String, Option<String>),
    /// A gate: the user's OK first.
    Wait(String),
    /// Every step is done: the job's result.
    Finish(String),
    Gone,
}

/// The values a repository's steps are filled with.
fn values(run: &Run, lane: &Lane) -> BTreeMap<String, String> {
    let mut v = run.params.clone();
    v.insert("repo".into(), lane.repo.clone());
    v.insert("repo_name".into(), Path::new(&lane.repo).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
    v.insert("scripts".into(), Path::new(&run.playbook.dir).join("scripts").display().to_string());
    v.insert("playbook".into(), run.playbook.name.clone());
    v
}

/// Runs a step's command in the repository: (worked, what it printed).
async fn shell(app: &Shared, repo: &str, cmd: &str) -> (bool, String) {
    let mut c = tokio::process::Command::new("sh");
    c.args(["-c", cmd]).current_dir(repo).env("PATH", &app.path).stdin(std::process::Stdio::null()).kill_on_drop(true);
    match tokio::time::timeout(Duration::from_secs(600), c.output()).await {
        Ok(Ok(o)) => {
            let mut t = String::from_utf8_lossy(&o.stdout).into_owned();
            t.push_str(&String::from_utf8_lossy(&o.stderr));
            (o.status.success(), tail(t.trim(), 4000))
        }
        Ok(Err(e)) => (false, format!("could not run it: {e}")),
        Err(_) => (false, "it took over 10 minutes and was stopped".into()),
    }
}

/// The last `n` characters (a command's end says how it went).
fn tail(s: &str, n: usize) -> String {
    let count = s.chars().count();
    if count <= n { s.to_string() } else { format!("…{}", s.chars().skip(count - n).collect::<String>()) }
}

/// The next thing to do in a job's repository: runs awak's own commands
/// (a step with only a command that works needs no agent), stops at a gate,
/// or gives the next step's message.
async fn drive(app: &Shared, job: &str) -> Action {
    let Some((id, li)) = lane_of(app, job) else { return Action::Gone };
    loop {
        let Some(run) = get_run(app, &id) else { return Action::Gone };
        let Some(lane) = run.lanes.get(li).cloned() else { return Action::Gone };
        if run.stopped || matches!(lane.state, LaneState::Done | LaneState::Failed | LaneState::Stopped) {
            return Action::Gone;
        }
        let n = run.playbook.steps.len();
        let i = lane.step;
        if i >= n {
            return Action::Finish(result_of(&run, &lane));
        }
        let step = run.playbook.steps[i].clone();
        let head = format!("Step {} of {n}: {}", i + 1, step.title);
        if step.gate && !lane.approved.contains(&i) {
            update_run(app, &id, |r| r.lanes[li].state = LaneState::Gate);
            return Action::Wait(head);
        }
        update_run(app, &id, |r| {
            r.lanes[li].state = LaneState::Running;
            r.lanes[li].steps[i].state = StepState::Running;
        });
        let v = values(&run, &lane);
        let mut prompt = fill(&step.prompt, &v, false);
        let worker = app.jobs.lock().unwrap().iter().find(|j| j.id == job).and_then(|j| j.worker.clone());
        if let Some(cmd) = &step.run {
            let cmd = fill(cmd, &v, true);
            let (ok, out) = shell(app, &lane.repo, &cmd).await;
            if let Some(w) = &worker {
                app.record(w, json!({"type": "awak_note", "text": format!("{head} · awak ran `{cmd}`: {}", if ok { "it worked" } else { "it failed" })}));
            }
            let alone = prompt.trim().is_empty();
            update_run(app, &id, |r| {
                let s = &mut r.lanes[li].steps[i];
                s.output = out.clone();
                if alone && ok {
                    s.state = StepState::Scripted;
                    r.lanes[li].step += 1;
                }
            });
            if alone && ok {
                continue;
            }
            let shown = if out.is_empty() { "(nothing)".to_string() } else { out };
            prompt = if alone {
                format!("awak ran `{cmd}` for this step and it failed. Its output:\n```\n{shown}\n```\nFind out why, do what the command was meant to do (fix it if it is the command), and check the result.")
            } else {
                format!("{prompt}\n\nawak ran `{cmd}` for this step first ({}). Its output:\n```\n{shown}\n```", if ok { "it worked" } else { "it failed" })
            };
        }
        let mut text = String::new();
        if !lane.told {
            text = intro(&run, &lane);
            update_run(app, &id, |r| r.lanes[li].told = true);
        }
        text.push_str(&format!("{head}\n\n{prompt}"));
        return Action::Deliver(text, step.model.clone().or_else(|| run.model.clone()));
    }
}

/// What the agent is told with its first step.
fn intro(run: &Run, lane: &Lane) -> String {
    let p = &run.playbook;
    let v = values(run, lane);
    let mut t = format!("You are running the playbook \"{}\" in {}: {}", p.name, lane.repo, p.description);
    if !p.intro.is_empty() {
        t.push_str(&format!("\n\n{}", fill(&p.intro, &v, false)));
    }
    t.push_str("\n\nThe steps come one at a time, each in its own message. Do only the step you are given, then reply with a short report: what you did, how you checked it, and anything I must know. Do not go on to the next step until it is sent.");
    if p.has_skill {
        t.push_str(&format!(" This playbook comes with a skill: read {}/SKILL.md first and follow it.", p.dir));
    }
    if let Some(s) = &p.skill {
        t.push_str(&format!(" Use the skill {s}."));
    }
    if !p.scripts.is_empty() {
        t.push_str(&format!(" Its scripts are in {}: {}.", v["scripts"], p.scripts.join(", ")));
    }
    t.push_str("\n\n");
    t
}

/// A finished repository's result: the last reply and each step's mark.
fn result_of(run: &Run, lane: &Lane) -> String {
    let last = lane.steps.iter().rev().find(|s| !s.reply.is_empty()).map(|s| s.reply.clone()).unwrap_or_default();
    let marks: Vec<String> = run
        .playbook
        .steps
        .iter()
        .zip(&lane.steps)
        .map(|(s, l)| format!("{} {}", if matches!(l.state, StepState::Done | StepState::Scripted) { "✓" } else { "✗" }, s.title))
        .collect();
    let all = format!("Playbook {}: {}", run.playbook.name, marks.join(" · "));
    if last.is_empty() { all } else { format!("{last}\n\n{all}") }
}

/// Acts on what `drive` decided, for a job whose chat exists.
async fn act(app: &Shared, job: &str, a: Action) {
    let worker = app.jobs.lock().unwrap().iter().find(|j| j.id == job).and_then(|j| j.worker.clone());
    match a {
        Action::Deliver(text, model) => {
            let Some(w) = worker else { return };
            switch_model(app, &w, model.as_deref());
            app.update(&w, |x| x.waiting_for = None);
            if let Err(e) = crate::ops::deliver(app, &w, &text, Some("awak")).await {
                crate::crew::finish(app, job, format!("Could not send the next step: {e}"), true);
            }
        }
        Action::Wait(head) => wait_at_gate(app, job, worker.as_deref(), &head),
        Action::Finish(result) => crate::crew::finish(app, job, result, false),
        Action::Gone => {}
    }
}

/// A step on another model: the chat's Claude starts again on it (the
/// conversation goes on).
fn switch_model(app: &Shared, w: &str, model: Option<&str>) {
    let Some(m) = model.filter(|m| !m.trim().is_empty()) else { return };
    if app.get(w).is_some_and(|x| x.model.as_deref() != Some(m)) {
        crate::ops::set_model(app, w, m);
        crate::ops::stop(app, w);
    }
}

fn wait_at_gate(app: &Shared, job: &str, worker: Option<&str>, head: &str) {
    let Some((id, li)) = lane_of(app, job) else { return };
    let Some(run) = get_run(app, &id) else { return };
    let repo = run.lanes.get(li).map(|l| l.repo.clone()).unwrap_or_default();
    if let Some(w) = worker {
        app.update(w, |x| x.waiting_for = Some(format!("your OK: {head}")));
    }
    app.notify_urgent(worker, format!("Playbook {}: your OK", run.playbook.name), format!("{head} waits in {repo} (Knowledge → Playbooks, or `awak playbook ok {}`).", run.id));
}

/// A job of a run starts (crew.rs, its chat just made): its first message,
/// if there is one now.
pub async fn begin(app: &Shared, job: &str) -> Option<String> {
    let worker = app.jobs.lock().unwrap().iter().find(|j| j.id == job).and_then(|j| j.worker.clone());
    match drive(app, job).await {
        Action::Deliver(text, model) => {
            if let Some(w) = &worker {
                switch_model(app, w, model.as_deref());
            }
            Some(text)
        }
        a => {
            act(app, job, a).await;
            None
        }
    }
}

/// The agent finished a step (its reply): note it and its cost, then go on.
pub async fn step_done(app: &Shared, job: &str, reply: &str) {
    let Some((id, li)) = lane_of(app, job) else { return };
    let worker = app.jobs.lock().unwrap().iter().find(|j| j.id == job).and_then(|j| j.worker.clone());
    let (usd, tokens) = worker.as_deref().and_then(|w| app.get(w)).map(|w| (w.api_usd, w.tokens_in + w.tokens_out)).unwrap_or_default();
    let ok = update_run(app, &id, |r| {
        let Some(l) = r.lanes.get_mut(li) else { return false };
        if l.state != LaneState::Running || l.step >= l.steps.len() {
            return false;
        }
        let (before_usd, before_tokens) = l.steps.iter().fold((0.0, 0), |(u, t), s| (u + s.usd, t + s.tokens));
        let s = &mut l.steps[l.step];
        s.state = StepState::Done;
        s.reply = shorten(reply.trim(), 600);
        s.usd = (usd - before_usd).max(0.0);
        s.tokens = tokens.saturating_sub(before_tokens);
        l.step += 1;
        true
    })
    .unwrap_or(false);
    if ok {
        let a = drive(app, job).await;
        act(app, job, a).await;
    } else {
        // Not a step of a running repository (a message after it ended):
        // the job finishes as any other.
        let doing = app.jobs.lock().unwrap().iter().any(|j| j.id == job && j.column == Column::Doing);
        if doing {
            crate::crew::finish(app, job, reply.to_string(), false);
        }
    }
}

/// A run's job ended (crew::finish): its repository is done or failed, and
/// the next one may start.
pub fn job_finished(app: &Shared, j: &crate::crew::Job) {
    let Some((id, li)) = j.run.as_deref().and_then(|r| r.split_once('/')).and_then(|(r, l)| Some((r.to_string(), l.parse::<usize>().ok()?))) else { return };
    let (usd, tokens) = j.worker.as_deref().and_then(|w| app.get(w)).map(|w| (w.api_usd, w.tokens_in + w.tokens_out)).unwrap_or_default();
    update_run(app, &id, |r| {
        let Some(l) = r.lanes.get_mut(li) else { return };
        l.usd = l.usd.max(usd);
        l.tokens = l.tokens.max(tokens);
        if l.state == LaneState::Stopped {
            return;
        }
        let all = l.step >= l.steps.len();
        l.state = if j.failed || !all { LaneState::Failed } else { LaneState::Done };
        if l.state == LaneState::Failed
            && let Some(s) = l.steps.get_mut(l.step)
        {
            s.state = StepState::Failed;
            if s.reply.is_empty() {
                s.reply = shorten(&j.result, 600);
            }
        }
    });
    if let Some(w) = &j.worker {
        app.update(w, |x| x.waiting_for = None);
    }
    pump(app, &id);
}

/// The user's OK for the gates a run waits at (one repository's, or all).
/// Returns how many go on.
pub fn approve(app: &Shared, id: &str, repo: Option<&str>) -> anyhow::Result<usize> {
    let run = get_run(app, id).ok_or_else(|| anyhow!("no playbook run {id}"))?;
    let repo = repo.map(|r| std::fs::canonicalize(crate::ops::expand(r)).map(|p| p.display().to_string()).unwrap_or_else(|_| r.to_string()));
    let mut jobs = vec![];
    update_run(app, &run.id, |r| {
        for l in r.lanes.iter_mut().filter(|l| l.state == LaneState::Gate) {
            if repo.as_ref().is_some_and(|x| *x != l.repo) {
                continue;
            }
            l.approved.push(l.step);
            l.state = LaneState::Running;
            if let Some(j) = &l.job {
                jobs.push(j.clone());
            }
        }
    });
    for j in &jobs {
        let (app, j) = (app.clone(), j.clone());
        tokio::spawn(async move {
            let a = drive(&app, &j).await;
            act(&app, &j, a).await;
        });
    }
    Ok(jobs.len())
}

/// After the pilot: the rest of the repositories go.
pub fn go_on(app: &Shared, id: &str) -> anyhow::Result<usize> {
    let run = get_run(app, id).ok_or_else(|| anyhow!("no playbook run {id}"))?;
    let left = run.lanes.iter().filter(|l| l.state == LaneState::Queued).count();
    update_run(app, &run.id, |r| r.pilot_ok = true);
    pump(app, &run.id);
    Ok(left)
}

/// Stops a run: what has not started will not, what runs is stopped.
pub fn stop(app: &Shared, id: &str) -> anyhow::Result<()> {
    let run = get_run(app, id).ok_or_else(|| anyhow!("no playbook run {id}"))?;
    let mut jobs = vec![];
    update_run(app, &run.id, |r| {
        r.stopped = true;
        for l in r.lanes.iter_mut() {
            match l.state {
                LaneState::Queued => l.state = LaneState::Stopped,
                LaneState::Running | LaneState::Gate => {
                    l.state = LaneState::Stopped;
                    jobs.extend(l.job.clone());
                }
                _ => {}
            }
        }
    });
    for j in jobs {
        let worker = app.jobs.lock().unwrap().iter().find(|x| x.id == j).and_then(|x| x.worker.clone());
        if let Some(w) = worker {
            crate::ops::stop(app, &w);
        }
        crate::crew::finish(app, &j, "Stopped with its playbook run.".into(), true);
    }
    Ok(())
}

/// Removes a finished run from the list (its jobs stay on the boards).
pub fn forget(app: &Shared, id: &str) -> anyhow::Result<()> {
    let run = get_run(app, id).ok_or_else(|| anyhow!("no playbook run {id}"))?;
    if !run.done() && !run.stopped {
        bail!("the run is not finished: stop it first");
    }
    app.playbook_runs.lock().unwrap().retain(|r| r.id != run.id);
    changed(app);
    Ok(())
}

/// A repository's cost so far: its chat's API price and tokens.
pub fn lane_cost(app: &Shared, l: &Lane) -> (f64, u64) {
    let worker = l.job.as_deref().and_then(|j| app.jobs.lock().unwrap().iter().find(|x| x.id == j).and_then(|x| x.worker.clone()));
    let now = worker.and_then(|w| app.get(&w)).map(|w| (w.api_usd, w.tokens_in + w.tokens_out)).unwrap_or_default();
    (now.0.max(l.usd), now.1.max(l.tokens))
}

/// "$0.42 · 31k tokens", and against what learning cost per repository.
pub fn cost_line(usd: f64, tokens: u64, learned: Option<&Learned>) -> String {
    let mut s = format!("${usd:.2} · {} tokens", crate::savings::k_tokens(tokens));
    if let Some(l) = learned.filter(|l| l.usd > 0.0)
        && usd > 0.0
    {
        s.push_str(&format!(" · {:+.0}% vs ${:.2} by hand", 100.0 * (usd / l.usd - 1.0), l.usd));
    }
    s
}

/// Repositories a run could be offered: chats' and crew members' folders,
/// newest first, then their sibling repositories.
pub fn known_repos(app: &Shared) -> Vec<String> {
    let mut ws = app.list();
    ws.sort_by_key(|w| std::cmp::Reverse(w.updated_at));
    let mut out: Vec<String> = vec![];
    let add = |p: String, out: &mut Vec<String>| {
        if !p.is_empty() && !out.contains(&p) && Path::new(&p).is_dir() && p != app.data.display().to_string() && !p.starts_with(&app.data.display().to_string()) {
            out.push(p);
        }
    };
    for w in ws.iter().filter(|w| w.kind == crate::app::Kind::Chat) {
        add(crate::ops::expand(&w.cwd), &mut out);
    }
    for c in app.crews.lock().unwrap().iter() {
        add(crate::ops::expand(&c.cwd), &mut out);
    }
    for j in app.jobs.lock().unwrap().iter() {
        if let Some(c) = &j.cwd {
            add(c.clone(), &mut out);
        }
    }
    let first: Vec<String> = out.clone();
    for p in crate::learn::siblings(&first, 200) {
        add(p, &mut out);
    }
    out.truncate(300);
    out
}

/// Repositories the run dialog ticks for a playbook: what learning left to
/// do, less the ones done in its runs since.
pub fn preselect(app: &Shared, p: &Playbook) -> Vec<String> {
    let done: Vec<String> = runs(app)
        .iter()
        .filter(|r| r.playbook.name == p.name)
        .flat_map(|r| r.lanes.iter().filter(|l| l.state == LaneState::Done).map(|l| l.repo.clone()))
        .collect();
    p.todo.iter().filter(|r| !done.contains(r) && Path::new(r.as_str()).is_dir()).cloned().collect()
}

/// `awak playbook …` through the socket: {"op": "playbook", "do": …}.
pub async fn ipc(app: &Shared, req: &serde_json::Value) -> anyhow::Result<serde_json::Value> {
    let s = |k: &str| req[k].as_str().map(str::to_string);
    let need = |k: &str| s(k).ok_or_else(|| anyhow!("missing {k}"));
    match req["do"].as_str().unwrap_or("") {
        "run" => {
            let ask: RunAsk = serde_json::from_value(req.clone())?;
            Ok(serde_json::to_value(start(app, ask)?)?)
        }
        "runs" => Ok(serde_json::to_value(runs(app))?),
        "status" => Ok(serde_json::to_value(get_run(app, &need("run")?).ok_or_else(|| anyhow!("no playbook run {}", need("run").unwrap_or_default()))?)?),
        "ok" => Ok(json!({"approved": approve(app, &need("run")?, s("repo").as_deref())?})),
        "continue" => Ok(json!({"started": go_on(app, &need("run")?)?})),
        "stop" => {
            stop(app, &need("run")?)?;
            Ok(json!({}))
        }
        "draft" => Ok(json!(crate::learn::propose(app, &need("workspace")?, Path::new(&need("dir")?))?)),
        "suggestions" => {
            let a = app.clone();
            let list = tokio::task::spawn_blocking(move || crate::learn::refresh(&a)).await?;
            Ok(serde_json::Value::Array(list.iter().map(crate::learn::to_json).collect()))
        }
        d => bail!("unknown playbook action {d}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const SAMPLE: &str = "---
name: bump-lib
description: Bumps the shared library in a service.
param.version: The library's new version
param.branch: Where to commit | deps/lib
model: small
concurrency: 2
pilot: 1
learned_from:
  - /src/a
  - /src/b
learned_usd: 1.25
learned_tokens: 40000
todo:
  - /src/c
---
Bump to {version} in {repo_name}.

## 1. Edit the manifest
@run: sh {scripts}/bump.sh {version}
Check the manifest says {version}.

## Build
```sh
## not a step: a comment in a fence
make test
```

## Commit
@gate
@model: big
Commit on {branch}. Keep {{braces}} as they are.
";

    #[test]
    fn a_playbook_reads_and_writes_back() {
        let p = parse(SAMPLE).unwrap();
        assert_eq!((p.name.as_str(), p.description.as_str()), ("bump-lib", "Bumps the shared library in a service."));
        assert_eq!(p.params, vec![
            Param { name: "version".into(), description: "The library's new version".into(), default: String::new() },
            Param { name: "branch".into(), description: "Where to commit".into(), default: "deps/lib".into() },
        ]);
        assert_eq!((p.model.as_deref(), p.concurrency, p.pilot), (Some("small"), Some(2), Some(1)));
        assert_eq!(p.learned, Some(Learned { from: vec!["/src/a".into(), "/src/b".into()], usd: 1.25, tokens: 40000 }));
        assert_eq!(p.todo, ["/src/c"]);
        assert_eq!(p.intro, "Bump to {version} in {repo_name}.");
        let titles: Vec<&str> = p.steps.iter().map(|s| s.title.as_str()).collect();
        assert_eq!(titles, ["Edit the manifest", "Build", "Commit"], "a heading in a code fence is not a step; numbers are dropped");
        assert_eq!(p.steps[0].run.as_deref(), Some("sh {scripts}/bump.sh {version}"));
        assert!(p.steps[1].prompt.contains("## not a step") && !p.steps[1].gate);
        assert!(p.steps[2].gate && p.steps[2].model.as_deref() == Some("big"));
        // Written back and read again: the same playbook.
        let again = parse(&to_markdown(&p)).unwrap();
        assert_eq!(again, p);
    }

    #[test]
    fn parameters_are_filled_in() {
        let mut v = BTreeMap::new();
        v.insert("version".to_string(), "2.0".to_string());
        v.insert("name".to_string(), "it's; rm -rf ~".to_string());
        assert_eq!(fill("to {version}, keep {{version}} and {other} and fn x() {}", &v, false), "to 2.0, keep {version} and {other} and fn x() {}");
        assert_eq!(fill("echo {name} {version}", &v, true), "echo 'it'\\''s; rm -rf ~' 2.0", "quoted in a command");
        assert_eq!(refs("a {x} {{y}} {Z} {x} {}"), ["x"]);
    }

    #[test]
    fn problems_are_listed() {
        let e = parse("no front matter").unwrap_err().to_string();
        assert!(e.contains("front matter"));
        let e = parse("---\nname: Bad Name\ncolour: red\nparam.repo: x\nparam.Flag: y\nconcurrency: lots\n---\n## Empty\n\n## Uses\n@wat\nSet {flag}.\n").unwrap_err().to_string();
        for want in ["name:", "description:", "unknown key \"colour\"", "\"repo\" is filled in by awak", "\"Flag\"", "concurrency must be a number", "step \"Empty\" is empty", "unknown option @wat", "uses {flag}, which is not a parameter"] {
            assert!(e.contains(want), "{want} in:\n{e}");
        }
        assert!(parse("---\nname: x\ndescription: y\n---\nno steps\n").unwrap_err().to_string().contains("no steps"));
    }

    #[test]
    fn starters_read_well_and_files_round_trip() {
        let data = crate::test_dir().join(format!("awak-playbooks-files-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&data);
        let names: Vec<String> = list_all(&data).0.into_iter().map(|p| p.name).collect();
        assert_eq!(names, ["add-feature-flag", "release", "upgrade-dependencies"]);
        delete(&data, "release").unwrap();
        assert_eq!(list_all(&data).0.len(), 2, "a deleted starter stays deleted");
        // Saved, renamed (scripts move with it), exported, imported.
        let p = save(&data, SAMPLE, None).unwrap();
        assert!(save(&data, SAMPLE, None).unwrap_err().to_string().contains("already"));
        std::fs::create_dir_all(dir(&data).join("bump-lib/scripts")).unwrap();
        std::fs::write(dir(&data).join("bump-lib/scripts/bump.sh"), "echo bumped\n").unwrap();
        std::fs::write(dir(&data).join("bump-lib/SKILL.md"), "---\nname: bump-lib\ndescription: x\n---\n").unwrap();
        let renamed = save(&data, &SAMPLE.replace("name: bump-lib", "name: bump-shared"), Some(&p.name)).unwrap();
        assert_eq!((renamed.scripts.clone(), renamed.has_skill), (vec!["bump.sh".to_string()], true));
        assert!(!dir(&data).join("bump-lib").exists());
        assert!(save(&data, &SAMPLE.replace("Commit on", "Use ghp_abc to commit on").replace("name: bump-lib", "name: bump-shared"), Some("bump-shared")).is_err(), "no tokens in a playbook");
        let file = export(&data, "bump-shared", &data).unwrap();
        assert!(import(&data, &file, false).unwrap_err().to_string().contains("--replace"));
        delete(&data, "bump-shared").unwrap();
        let back = import(&data, &file, false).unwrap();
        assert_eq!((back.name.as_str(), back.scripts.len(), back.has_skill), ("bump-shared", 1, true));
        assert_eq!(std::fs::read_to_string(dir(&data).join("bump-shared/scripts/bump.sh")).unwrap(), "echo bumped\n");
        // A bare playbook.md imports too; a broken one is listed with its problem.
        std::fs::write(data.join("x.md"), STARTERS[0]).unwrap();
        assert_eq!(import(&data, &data.join("x.md"), false).unwrap().name, "release");
        std::fs::create_dir_all(dir(&data).join("broken")).unwrap();
        std::fs::write(dir(&data).join("broken/playbook.md"), "---\nname: broken\n---\n").unwrap();
        let (_, bad) = list_all(&data);
        assert_eq!(bad.len(), 1);
        assert!(bad[0].1.contains("description"));
        let _ = std::fs::remove_dir_all(&data);
    }

    /// A stand-in for `claude -p`: answers each message after a moment,
    /// reporting some tokens.
    fn fake_claude(dir: &Path) -> String {
        let p = dir.join("fake-claude");
        std::fs::write(
            &p,
            "#!/bin/sh\n\
             echo '{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"s1\",\"model\":\"fake\"}'\n\
             while IFS= read -r line; do sleep 0.3; \
             echo '{\"type\":\"result\",\"subtype\":\"success\",\"result\":\"Step done, checked.\",\"is_error\":false,\"usage\":{\"input_tokens\":100,\"output_tokens\":40}}'; done\n",
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p.display().to_string()
    }

    async fn wait_for(what: &str, mut f: impl FnMut() -> bool) {
        for _ in 0..300 {
            if f() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("timed out waiting for {what}");
    }

    /// What awak sent a chat, in order.
    fn sent(app: &Shared, ws: &str) -> Vec<String> {
        app.events(ws, 1000).into_iter().filter(|e| e["type"] == "awak_user").map(|e| e["text"].as_str().unwrap_or("").to_string()).collect()
    }

    fn states(app: &Shared, id: &str) -> Vec<LaneState> {
        get_run(app, id).unwrap().lanes.iter().map(|l| l.state).collect()
    }

    #[tokio::test]
    async fn a_run_across_three_repositories() {
        let dir = crate::test_dir().join(format!("awak-playbook-run-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let repos: Vec<PathBuf> = ["shop", "shop-api", "billing"].iter().map(|r| dir.join("src").join(r)).collect();
        for r in &repos {
            std::fs::create_dir_all(r).unwrap();
        }
        let claude = fake_claude(&dir);
        let app = std::sync::Arc::new(crate::app::App::load(dir.join("data"), claude, std::env::var("PATH").unwrap()).unwrap());
        app.save_settings(crate::app::Settings { crew_max_subagents: 3, ..Default::default() });
        tokio::spawn(crate::crew::run(app.clone()));
        let ask = |repos: &[PathBuf]| RunAsk {
            playbook: "ship-it".into(),
            repos: repos.iter().map(|r| r.display().to_string()).collect(),
            params: [("what".to_string(), "the fix".to_string())].into(),
            concurrency: Some(2),
            ..RunAsk::default()
        };
        save(&app.data, "---\nname: ship-it\ndescription: Ships a fix.\nparam.what: What to ship\n---\nShip {what}.\n\n## Look\n@run: echo looked > looked.txt\n\n## Change\nChange {repo_name} for {what}.\n\n## Ship\n@gate\nShip {what}.\n", None).unwrap();
        assert!(start(&app, ask(&repos)).unwrap_err().to_string().contains("no crew"), "a run needs a crew");
        let c = crate::crew::hire(&app, crate::crew::Hire { name: "Rina".into(), cwd: dir.display().to_string(), ..Default::default() }).await.unwrap();
        let mut bad = ask(&repos);
        bad.params.clear();
        assert!(start(&app, bad).unwrap_err().to_string().contains("what"), "a parameter without a default must be given");

        let run = start(&app, ask(&repos)).unwrap();
        assert_eq!(states(&app, &run.id), [LaneState::Running, LaneState::Running, LaneState::Queued], "two at a time");
        // One job per repository, working there.
        let job_of = |app: &Shared, i: usize| {
            let j = get_run(app, &run.id).unwrap().lanes[i].job.clone().unwrap();
            app.jobs.lock().unwrap().iter().find(|x| x.id == j).cloned().unwrap()
        };
        assert_eq!(job_of(&app, 0).cwd.as_deref(), Some(repos[0].canonicalize().unwrap().display().to_string().as_str()));
        assert_eq!(job_of(&app, 1).crew, c.id);
        // The script ran by itself; the agent got step 2, then the gate holds.
        wait_for("both at the gate", || states(&app, &run.id)[..2] == [LaneState::Gate, LaneState::Gate]).await;
        assert!(repos[0].join("looked.txt").exists() && repos[1].join("looked.txt").exists());
        let r = get_run(&app, &run.id).unwrap();
        assert_eq!(r.lanes[0].steps[0].state, StepState::Scripted);
        assert_eq!(r.lanes[0].steps[1].state, StepState::Done);
        assert_eq!(r.lanes[0].steps[2].state, StepState::Pending);
        let w0 = job_of(&app, 0).worker.unwrap();
        let msgs = sent(&app, &w0);
        assert_eq!(msgs.len(), 1, "nothing past the gate: {msgs:?}");
        assert!(msgs[0].contains("playbook \"ship-it\"") && msgs[0].contains("Step 2 of 3: Change") && msgs[0].contains("Change shop for the fix."), "{}", msgs[0]);
        assert!(!msgs[0].contains("Step 1 of 3"), "the script needed no agent");
        assert!(app.get(&w0).unwrap().waiting_for.unwrap().contains("Step 3 of 3"));
        assert_eq!(states(&app, &run.id)[2], LaneState::Queued, "the third waits for room");

        // OK for one repository: it ships, finishes, and the third starts.
        assert_eq!(approve(&app, &run.id, Some(&repos[0].display().to_string())).unwrap(), 1);
        wait_for("first done", || states(&app, &run.id)[0] == LaneState::Done).await;
        let msgs = sent(&app, &w0);
        assert!(msgs.len() == 2 && msgs[1].contains("Step 3 of 3: Ship") && msgs[1].contains("Ship the fix."), "{msgs:?}");
        assert!(!msgs[1].contains("You are running the playbook"), "the intro goes once");
        let j0 = job_of(&app, 0);
        assert_eq!(j0.column, Column::Done);
        assert!(j0.result.contains("✓ Look · ✓ Change · ✓ Ship"), "{}", j0.result);
        wait_for("third at its gate", || states(&app, &run.id)[2] == LaneState::Gate).await;
        // Cost per repository: two turns of 140 tokens, by step.
        let r = get_run(&app, &run.id).unwrap();
        let (usd, tokens) = lane_cost(&app, &r.lanes[0]);
        assert_eq!(tokens, 280);
        assert_eq!(r.lanes[0].steps.iter().map(|s| s.tokens).sum::<u64>(), 280);
        assert!(usd > 0.0 && (r.lanes[0].steps.iter().map(|s| s.usd).sum::<f64>() - usd).abs() < 1e-9);
        assert!(r.summary().contains("1 done") && r.summary().contains("wait for your OK"), "{}", r.summary());
        // OK for all, then everything is done.
        assert_eq!(approve(&app, &run.id, None).unwrap(), 2);
        wait_for("all done", || get_run(&app, &run.id).unwrap().done()).await;
        assert_eq!(states(&app, &run.id), [LaneState::Done; 3]);

        // A pilot: one repository first, then the user says go on.
        let mut p = ask(&repos);
        p.pilot = Some(1);
        let pilot = start(&app, p).unwrap();
        assert_eq!(states(&app, &pilot.id), [LaneState::Running, LaneState::Queued, LaneState::Queued], "only the pilot");
        wait_for("pilot at its gate", || states(&app, &pilot.id)[0] == LaneState::Gate).await;
        approve(&app, &pilot.id, None).unwrap();
        wait_for("pilot done", || get_run(&app, &pilot.id).unwrap().pilot_waiting()).await;
        assert_eq!(states(&app, &pilot.id)[1..], [LaneState::Queued, LaneState::Queued], "the rest waits for the user");
        assert_eq!(go_on(&app, &pilot.id).unwrap(), 2);
        assert_eq!(states(&app, &pilot.id)[1..], [LaneState::Running, LaneState::Running]);
        // Stopped: what runs ends, nothing more starts.
        wait_for("at the gates", || states(&app, &pilot.id)[1..] == [LaneState::Gate, LaneState::Gate]).await;
        stop(&app, &pilot.id).unwrap();
        assert_eq!(states(&app, &pilot.id)[1..], [LaneState::Stopped, LaneState::Stopped]);
        assert!(get_run(&app, &pilot.id).unwrap().lanes[1..].iter().all(|l| app.jobs.lock().unwrap().iter().any(|j| Some(&j.id) == l.job.as_ref() && j.column == Column::Done && j.failed)));
        // The runs are kept for the next start.
        let again = crate::app::App::load(dir.join("data"), "claude".into(), String::new()).unwrap();
        assert_eq!(again.playbook_runs.lock().unwrap().len(), 2);

        // Through the socket, as `awak playbook …` asks.
        let listener = crate::ipc::bind(&app.socket).await.unwrap();
        tokio::spawn(crate::ipc::serve(app.clone(), listener));
        let r = crate::ipc::call(&app.socket, json!({"op": "playbook", "do": "runs"})).await.unwrap();
        assert_eq!(r.as_array().unwrap().len(), 2);
        let r = crate::ipc::call(&app.socket, json!({"op": "playbook", "do": "status", "run": &run.id[..6]})).await.unwrap();
        assert_eq!(r["playbook"]["name"], "ship-it");
        let r = crate::ipc::call(&app.socket, json!({"op": "playbook", "do": "run", "playbook": "ship-it", "repos": [repos[2]], "params": {"what": "x"}, "crew": "Rina"})).await.unwrap();
        assert_eq!(r["lanes"].as_array().unwrap().len(), 1);
        assert!(crate::ipc::call(&app.socket, json!({"op": "playbook", "do": "run", "playbook": "nope", "repos": [repos[2]]})).await.is_err());
        stop(&app, r["id"].as_str().unwrap()).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

}
