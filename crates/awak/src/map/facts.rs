//! What a project is and how it is built, from its own files (no AI):
//! manifests (Cargo.toml, package.json, go.mod, pom.xml, pyproject.toml),
//! CI workflows, Makefile targets and the commands its CLAUDE.md, AGENTS.md
//! and README give; plus the files git says changed most lately, and a
//! one-line purpose for each folder.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::lang::{clip, first_sentence};

#[derive(Serialize, Deserialize, Default, Debug, Clone, PartialEq)]
pub struct Facts {
    pub name: String,
    /// The README's first paragraph (or a manifest's description).
    pub about: String,
    /// Language → files, the most first.
    pub languages: Vec<(String, usize)>,
    pub commands: Vec<Command>,
    pub entry_points: Vec<String>,
    /// CI workflow files.
    pub ci: Vec<String>,
    /// Notes for agents the project keeps (CLAUDE.md, AGENTS.md, …).
    pub agent_docs: Vec<String>,
}

#[derive(Serialize, Deserialize, Default, Debug, Clone, PartialEq)]
pub struct Command {
    /// build, test, check, run, release, ci.
    pub kind: String,
    pub cmd: String,
    /// The file it came from.
    pub from: String,
}

/// The project's files the map knows (path, language, lines), by path.
fn files(c: &Connection) -> rusqlite::Result<Vec<(String, String, i64)>> {
    c.prepare("SELECT path, lang, lines FROM files ORDER BY path")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect()
}

pub fn gather(root: &Path, c: &Connection) -> rusqlite::Result<Facts> {
    let files = files(c)?;
    let have: HashSet<&str> = files.iter().map(|f| f.0.as_str()).collect();
    let read = |rel: &str| std::fs::read_to_string(root.join(rel)).ok();
    // Its name: the repository's (a worktree's folder can be named anything),
    // else the root manifest's, else the folder's.
    let remote = super::git(root, &["remote", "get-url", "origin"])
        .and_then(|u| u.trim().trim_end_matches('/').trim_end_matches(".git").rsplit(['/', ':']).next().map(str::to_string))
        .filter(|n| !n.is_empty());
    let manifest = read("Cargo.toml")
        .and_then(|t| toml_value(&t, "package", "name"))
        .or_else(|| read("package.json").and_then(|t| serde_json::from_str::<Value>(&t).ok()).and_then(|v| v["name"].as_str().map(str::to_string)));
    let folder = root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let mut f = Facts { name: remote.or(manifest).unwrap_or(folder), ..Facts::default() };

    // Languages: parsed ones by name, others by extension.
    let mut langs: HashMap<String, usize> = HashMap::new();
    for (path, lang, _) in &files {
        let name = if lang.is_empty() { other_language(path).unwrap_or("") } else { lang.as_str() };
        if !name.is_empty() {
            *langs.entry(name.to_string()).or_default() += 1;
        }
    }
    let mut langs: Vec<(String, usize)> = langs.into_iter().collect();
    langs.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    langs.truncate(6);
    f.languages = langs;

    // What it is: the README, else the root manifest.
    let readme = ["README.md", "readme.md", "README", "README.rst", "README.txt"].iter().find(|r| have.contains(**r));
    f.about = readme.and_then(|r| read(r)).map(|t| first_paragraph(&t)).unwrap_or_default();
    if f.about.is_empty() {
        f.about = read("Cargo.toml")
            .and_then(|t| toml_value(&t, "package", "description"))
            .or_else(|| read("package.json").and_then(|t| serde_json::from_str::<Value>(&t).ok()).and_then(|v| v["description"].as_str().map(str::to_string)))
            .unwrap_or_default();
    }

    // Commands: those the project's notes give first (chosen by people),
    // then what the manifests, the Makefile and CI imply.
    let mut cmds: Vec<Command> = Vec::new();
    for doc in ["CLAUDE.md", "AGENTS.md", "CONTRIBUTING.md", "README.md"] {
        if have.contains(doc) || root.join(doc).is_file() {
            if matches!(doc, "CLAUDE.md" | "AGENTS.md") {
                f.agent_docs.push(doc.to_string());
            }
            for cmd in doc_commands(&read(doc).unwrap_or_default()) {
                cmds.push(Command { kind: kind_of(&cmd).into(), cmd, from: doc.into() });
            }
        }
    }
    let shallow = |p: &str| p.matches('/').count() <= 2;
    for (path, _, _) in files.iter().filter(|f| shallow(&f.0)) {
        let (dir, name) = path.rsplit_once('/').unwrap_or(("", path.as_str()));
        let cd = |c: &str| if dir.is_empty() { c.to_string() } else { format!("cd {dir} && {c}") };
        let mut add = |kind: &str, cmd: String| cmds.push(Command { kind: kind.into(), cmd, from: path.clone() });
        match name {
            // A crate inside a workspace is built from the workspace.
            "Cargo.toml" if dir.is_empty() || !have.contains("Cargo.toml") => {
                add("build", cd("cargo build"));
                add("test", cd("cargo test"));
                add("check", cd("cargo clippy"));
            }
            "package.json" => {
                let Some(v) = read(path).and_then(|t| serde_json::from_str::<Value>(&t).ok()) else { continue };
                let lock = |n: &str| have.contains(format!("{}{n}", if dir.is_empty() { String::new() } else { format!("{dir}/") }).as_str());
                let runner = if lock("bun.lock") || lock("bun.lockb") || root.join(dir).join("bun.lock").exists() || root.join(dir).join("bun.lockb").exists() {
                    "bun run"
                } else if root.join(dir).join("pnpm-lock.yaml").exists() {
                    "pnpm run"
                } else if root.join(dir).join("yarn.lock").exists() {
                    "yarn"
                } else {
                    "npm run"
                };
                for (script, _) in v["scripts"].as_object().into_iter().flatten() {
                    let kind = kind_of(script);
                    if kind != "other" && !script.starts_with("pre") && !script.starts_with("post") {
                        add(kind, cd(&format!("{runner} {script}")));
                    }
                }
                for k in ["main", "module"] {
                    if let Some(m) = v[k].as_str() {
                        f.entry_points.push(super::normalize(&super::join(dir, m)).unwrap_or_default());
                    }
                }
            }
            "go.mod" => {
                add("build", cd("go build ./..."));
                add("test", cd("go test ./..."));
                add("check", cd("go vet ./..."));
            }
            "pom.xml" => {
                add("build", cd("mvn package"));
                add("test", cd("mvn test"));
            }
            "build.gradle" | "build.gradle.kts" => {
                let g = if root.join(dir).join("gradlew").exists() { "./gradlew" } else { "gradle" };
                add("build", cd(&format!("{g} build")));
                add("test", cd(&format!("{g} test")));
            }
            "pyproject.toml" => {
                let t = read(path).unwrap_or_default();
                if t.contains("pytest") || have.iter().any(|p| p.starts_with("tests/") || p.contains("/tests/")) {
                    add("test", cd("pytest"));
                }
                if t.contains("[tool.ruff") {
                    add("check", cd("ruff check ."));
                }
                if t.contains("[tool.mypy") {
                    add("check", cd("mypy ."));
                }
            }
            "Makefile" | "makefile" | "GNUmakefile" if dir.is_empty() => {
                for t in make_targets(&read(path).unwrap_or_default()) {
                    let k = kind_of(&t);
                    add(if k == "other" { "run" } else { k }, format!("make {t}"));
                }
            }
            _ => {}
        }
    }
    // CI: the workflows and the commands they run.
    if let Ok(dir) = std::fs::read_dir(root.join(".github/workflows")) {
        let mut names: Vec<String> = dir.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.ends_with(".yml") || n.ends_with(".yaml")).collect();
        names.sort();
        for n in &names {
            let from = format!(".github/workflows/{n}");
            for cmd in workflow_runs(&read(&from).unwrap_or_default()) {
                cmds.push(Command { kind: "ci".into(), cmd, from: from.clone() });
            }
        }
        f.ci = names.into_iter().map(|n| format!(".github/workflows/{n}")).collect();
    }
    f.commands = pick_commands(cmds);

    // Entry points: main functions, and the usual first files.
    let mains: Vec<String> = c
        .prepare("SELECT DISTINCT file FROM symbols WHERE name = 'main' AND kind = 'fn' ORDER BY file")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    f.entry_points.extend(mains);
    for (p, _, _) in &files {
        let name = p.rsplit('/').next().unwrap_or(p);
        let usual = matches!(name, "__main__.py" | "manage.py")
            || ["src/main.ts", "src/main.js", "src/index.ts", "src/index.js", "src/main.tsx", "src/index.tsx"].iter().any(|e| p == e || p.ends_with(&format!("/{e}")));
        if usual && shallow(p) {
            f.entry_points.push(p.clone());
        }
    }
    let mut seen = HashSet::new();
    f.entry_points.retain(|e| !e.is_empty() && !e.ends_with("build.rs") && have.contains(e.as_str()) && seen.insert(e.clone()));
    // Examples, prototypes and tests after the project's own.
    let aside = |e: &str| ["example", "prototype", "test", "bench", "fixture", "tools/"].iter().any(|w| e.contains(w));
    f.entry_points.sort_by_key(|e| (aside(e), e.matches('/').count(), e.clone()));
    f.entry_points.truncate(6);
    Ok(f)
}

/// Commands, people's first: at most five of each kind, no repeats, and
/// no bare `cargo build` when the notes give a fuller one.
fn pick_commands(all: Vec<Command>) -> Vec<Command> {
    let mut out: Vec<Command> = Vec::new();
    let mut per: HashMap<String, usize> = HashMap::new();
    for c in all {
        let generic_covered = out.iter().any(|o| o.cmd.starts_with(&c.cmd) || o.cmd == c.cmd);
        let n = per.entry(c.kind.clone()).or_default();
        if generic_covered || *n >= if c.kind == "ci" { 8 } else { 5 } {
            continue;
        }
        *n += 1;
        out.push(c);
    }
    let order = |k: &str| ["build", "test", "check", "run", "release", "ci", "other"].iter().position(|x| *x == k).unwrap_or(9);
    out.sort_by_key(|c| order(&c.kind));
    out
}

/// What a command is for, by its words.
pub fn kind_of(cmd: &str) -> &'static str {
    let l = cmd.to_lowercase();
    let has = |ws: &[&str]| ws.iter().any(|w| l.contains(w));
    if has(&["test", "e2e", "spec", "pytest"]) {
        "test"
    } else if has(&["clippy", "lint", "fmt", "format", " vet", "ruff", "eslint", "check", "typecheck", "deny", "audit", "mypy"]) {
        "check"
    } else if has(&["deploy", "publish", "release.sh", "git tag", "upload"]) {
        "release"
    } else if has(&["build", "compile", "package", "bundle", "install"]) {
        "build"
    } else if has(&["run", "serve", "dev", "start", "watch", "preview"]) {
        "run"
    } else {
        "other"
    }
}

const TOOLS: &[&str] = &[
    "cargo ", "npm ", "npx ", "bun ", "bunx ", "pnpm ", "yarn ", "make ", "go ", "mvn ", "./mvnw ", "gradle ", "./gradlew ",
    "pytest", "python ", "python3 ", "uv ", "poetry ", "tox", "nox", "just ", "deno ", "dotnet ", "swift ", "docker compose ",
    "./", "scripts/", "deploy/", "bin/", "tools/", "git tag ",
];

/// Commands written in Markdown: inline `code` and lines of shell blocks
/// that start with a build tool or a script of the project.
pub fn doc_commands(md: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut in_block = false;
    for line in md.lines() {
        let t = line.trim();
        if t.starts_with("```") {
            in_block = !in_block;
            continue;
        }
        if in_block {
            found.push(t.trim_start_matches("$ ").to_string());
            continue;
        }
        let mut rest = line;
        while let Some(a) = rest.find('`') {
            let after = &rest[a + 1..];
            let Some(b) = after.find('`') else { break };
            found.push(after[..b].to_string());
            rest = &after[b + 1..];
        }
    }
    let mut seen = HashSet::new();
    found
        .into_iter()
        .map(|c| c.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|c| {
            let body = c.split(" && ").last().unwrap_or(c);
            c.len() >= 5 && c.len() <= 120 && !c.contains('\n') && (TOOLS.iter().any(|t| c.starts_with(t) || body.starts_with(t)) || (c.starts_with("cd ") && c.contains(" && ")))
        })
        .filter(|c| {
            // `deploy/x.service` is a file named in prose, not a command.
            let first = c.split(" && ").last().unwrap_or(c).split_whitespace().next().unwrap_or("");
            let ext = first.rsplit_once('/').map(|(_, n)| n).unwrap_or(first).rsplit_once('.').map(|(_, e)| e);
            !first.contains('/') || ext.is_none_or(|e| matches!(e, "sh" | "py" | "js" | "ts" | "rb" | "pl" | "bash" | "ps1"))
        })
        .filter(|c| seen.insert(c.clone()))
        .collect()
}

/// A Makefile's own targets (not .PHONY and friends, not variables).
fn make_targets(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for l in text.lines() {
        if l.starts_with(['\t', ' ', '.', '#']) {
            continue;
        }
        let Some((name, rest)) = l.split_once(':') else { continue };
        if rest.starts_with('=') || name.contains(['=', '$', '%', ' ']) || name.is_empty() {
            continue;
        }
        if !out.contains(&name.to_string()) {
            out.push(name.to_string());
        }
        if out.len() >= 12 {
            break;
        }
    }
    out
}

/// The commands a GitHub Actions workflow runs (the first line of each
/// `run:` step), without the plumbing.
fn workflow_runs(yml: &str) -> Vec<String> {
    let lines: Vec<&str> = yml.lines().collect();
    let mut out = Vec::new();
    for (i, l) in lines.iter().enumerate() {
        let t = l.trim_start().trim_start_matches("- ").trim_start();
        let Some(v) = t.strip_prefix("run:") else { continue };
        let v = v.trim();
        let cmd = if v.is_empty() || v.starts_with('|') || v.starts_with('>') {
            let indent = l.len() - l.trim_start().len();
            lines[i + 1..]
                .iter()
                .take_while(|n| n.trim().is_empty() || n.len() - n.trim_start().len() > indent)
                .map(|n| n.trim())
                .find(|n| !n.is_empty() && !n.starts_with('#') && !plumbing(n))
                .unwrap_or("")
                .to_string()
        } else {
            v.to_string()
        };
        let cmd = cmd.split_whitespace().collect::<Vec<_>>().join(" ");
        if !cmd.is_empty() && !plumbing(&cmd) && cmd.len() <= 120 && !out.contains(&cmd) {
            out.push(cmd);
        }
    }
    out
}

fn plumbing(cmd: &str) -> bool {
    ["echo ", "set -", "export ", "sudo apt", "apt-get", "git config", "mkdir ", "cd ", "ls", "cat ", "curl ", "rustup ", "chmod "]
        .iter()
        .any(|p| cmd.starts_with(p))
}

/// The first paragraph of prose in a README: no headings, badges, images
/// or HTML; at most two sentences.
pub fn first_paragraph(md: &str) -> String {
    let mut para: Vec<&str> = Vec::new();
    let mut in_block = false;
    for l in md.lines() {
        let t = l.trim();
        if t.starts_with("```") {
            in_block = !in_block;
            continue;
        }
        if in_block {
            continue;
        }
        let noise = t.starts_with('#') || t.starts_with('<') || t.starts_with("[![") || t.starts_with("![") || t.starts_with('|') || t.starts_with("---") || t.starts_with("===");
        if t.is_empty() || noise {
            if !para.is_empty() {
                break;
            }
            continue;
        }
        para.push(t);
    }
    let text = strip_markdown(&para.join(" "));
    // One sentence, or two short ones.
    let mut out = String::new();
    for (n, s) in text.split_inclusive(". ").enumerate() {
        if n >= 2 || (n == 1 && (out.len() >= 80 || out.len() + s.len() > 240)) {
            break;
        }
        out.push_str(s);
    }
    clip(out.trim(), 280)
}

/// `[text](url)` → text; `**x**`, `` `x` `` → x.
fn strip_markdown(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(a) = rest.find('[') {
        out.push_str(&rest[..a]);
        let after = &rest[a + 1..];
        match (after.find("]("), after.find(']')) {
            (Some(b), Some(c)) if b == c => {
                out.push_str(&after[..b]);
                let url = &after[b + 2..];
                rest = url.find(')').map(|e| &url[e + 1..]).unwrap_or("");
            }
            _ => {
                out.push('[');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out.replace("**", "").replace('`', "")
}

/// A value from a TOML section, written `key = "value"` (no TOML parser).
pub fn toml_value(text: &str, section: &str, key: &str) -> Option<String> {
    let mut inside = false;
    for l in text.lines().map(str::trim) {
        if l.starts_with('[') {
            inside = l == format!("[{section}]");
            continue;
        }
        if inside
            && let Some((k, v)) = l.split_once('=')
            && k.trim() == key
        {
            return Some(v.trim().trim_matches('"').to_string());
        }
    }
    None
}

fn other_language(path: &str) -> Option<&'static str> {
    let ext = path.rsplit_once('.')?.1.to_ascii_lowercase();
    Some(match ext.as_str() {
        "c" | "h" => "C",
        "cc" | "cpp" | "cxx" | "hpp" => "C++",
        "cs" => "C#",
        "kt" | "kts" => "Kotlin",
        "swift" => "Swift",
        "m" | "mm" => "Objective-C",
        "rb" => "Ruby",
        "php" => "PHP",
        "scala" => "Scala",
        "dart" => "Dart",
        "lua" => "Lua",
        "zig" => "Zig",
        "ex" | "exs" => "Elixir",
        "vue" => "Vue",
        "sh" | "bash" => "Shell",
        "sql" => "SQL",
        _ => return None,
    })
}

/// The files changed in the most commits over the last 90 days (that the
/// map still has).
pub fn hot_spots(root: &Path, c: &Connection) -> rusqlite::Result<Vec<(String, u32)>> {
    let Some(log) = super::git(root, &["log", "--since=90.days", "--no-merges", "--name-only", "--format=", "-n", "2000"]) else { return Ok(vec![]) };
    // Code only: manifests change with every release, not with the work.
    let have: HashSet<String> = files(c)?.into_iter().filter(|f| !f.1.is_empty()).map(|f| f.0).collect();
    let mut n: HashMap<&str, u32> = HashMap::new();
    for l in log.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if have.contains(l) {
            *n.entry(l).or_default() += 1;
        }
    }
    let mut v: Vec<(String, u32)> = n.into_iter().map(|(k, v)| (k.to_string(), v)).collect();
    v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    v.truncate(10);
    Ok(v)
}

/// Every folder with the number of files below it, by path.
pub fn folders(c: &Connection) -> rusqlite::Result<BTreeMap<String, (usize, i64)>> {
    let mut out: BTreeMap<String, (usize, i64)> = BTreeMap::new();
    for (p, _, lines) in files(c)? {
        let mut d = p.as_str();
        while let Some((parent, _)) = d.rsplit_once('/') {
            let e = out.entry(parent.to_string()).or_default();
            e.0 += 1;
            e.1 += lines;
            d = parent;
        }
    }
    Ok(out)
}

/// One line on what a folder is for, without AI: its README, the doc
/// comment of its module file (mod.rs, lib.rs, `__init__.py`, a Go package
/// comment, index.ts, or the `x.rs` beside an `x/` folder), its manifest's
/// description, else the names of its biggest files.
pub fn purpose(root: &Path, c: &Connection, dir: &str) -> String {
    let read = |rel: &str| std::fs::read_to_string(root.join(rel)).ok();
    let j = |n: &str| super::join(dir, n);
    for r in ["README.md", "readme.md", "README"] {
        if let Some(t) = read(&j(r)) {
            let p = first_paragraph(&t);
            let s = if p.is_empty() { t.lines().find(|l| l.starts_with('#')).map(|l| l.trim_start_matches('#').trim().to_string()).unwrap_or_default() } else { first_sentence(&p) };
            if !s.is_empty() {
                return s;
            }
        }
    }
    let doc = |rel: &str| -> Option<String> {
        c.query_row("SELECT doc FROM files WHERE path = ?1", [rel], |r| r.get::<_, String>(0)).ok().filter(|d| !d.is_empty())
    };
    let mut cands: Vec<String> = ["mod.rs", "lib.rs", "main.rs", "__init__.py", "index.ts", "index.js", "doc.go", "main.go"].iter().map(|n| j(n)).collect();
    cands.push(format!("{dir}.rs"));
    if let Some(d) = cands.iter().find_map(|f| doc(f)) {
        return d;
    }
    // A Go package comment in any of its files.
    if let Ok(d) = c.query_row(
        "SELECT doc FROM files WHERE path LIKE ?1 || '/%.go' AND path NOT LIKE ?1 || '/%/%' AND doc LIKE 'Package %' ORDER BY path LIMIT 1",
        [dir],
        |r| r.get::<_, String>(0),
    ) {
        return d;
    }
    if let Some(d) = read(&j("Cargo.toml")).and_then(|t| toml_value(&t, "package", "description")) {
        return first_sentence(&d);
    }
    if let Some(d) = read(&j("package.json")).and_then(|t| serde_json::from_str::<Value>(&t).ok()).and_then(|v| v["description"].as_str().map(first_sentence)) {
        return d;
    }
    // Mostly subfolders: name them, the biggest first.
    let all = folders(c).unwrap_or_default();
    let total = all.get(dir).map(|t| t.0).unwrap_or(0);
    let prefix = format!("{dir}/");
    let mut subs: Vec<(&str, usize)> =
        all.range(prefix.clone()..).take_while(|(k, _)| k.starts_with(&prefix)).filter(|(k, _)| !k[prefix.len()..].contains('/')).map(|(k, v)| (&k[prefix.len()..], v.0)).collect();
    if total > 0 && subs.iter().map(|s| s.1).sum::<usize>() * 10 >= total * 7 {
        subs.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
        let names: Vec<String> = subs.iter().take(4).map(|(n, k)| format!("{n}/ ({k})")).collect();
        return format!("{}{}", names.join(", "), if subs.len() > 4 { ", …" } else { "" });
    }
    // Its biggest files, code first, by name.
    let big: Vec<String> = c
        .prepare("SELECT path FROM files WHERE path LIKE ?1 || '/%' AND path NOT LIKE ?1 || '/%/%' ORDER BY lang = '', lines DESC, path LIMIT 4")
        .and_then(|mut q| q.query_map([dir], |r| r.get::<_, String>(0))?.collect())
        .unwrap_or_default();
    if big.is_empty() {
        return String::new();
    }
    let names: Vec<&str> = big.iter().map(|p| p.rsplit('/').next().unwrap_or(p)).collect();
    format!("{}…", names.join(", "))
}
