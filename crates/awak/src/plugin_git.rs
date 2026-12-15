//! Plugins from git repositories: a URL, a ref (branch, tag or commit;
//! empty for the remote's default branch) and a folder in the repo. One
//! clone per URL in <data>/plugin-src/<hash>/repo (blobs fetched as
//! needed), each plugin folder checked out on its own in
//! <data>/plugin-src/<hash>/work/<folder>/ (kept, so a Rust plugin's
//! target/ build cache stays) and installed from there with
//! plugins::install. Where it came from is in the plugin's source.json.
//! A branch is checked for new commits every few hours (auto update);
//! "Reload from repo" (`awak plugin update`) does it now.
//!
//! git runs as the user, with their credentials (ssh keys, credential
//! helpers). Nothing from the repo runs here except what installing does:
//! a Rust plugin is built, which runs its build script.

use std::collections::HashSet;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail};
use serde::{Deserialize, Serialize};
use sha2::Digest;

use crate::app::Shared;

/// How often a branch is checked for new commits.
const EVERY: Duration = Duration::from_secs(4 * 3600);
/// A git command that takes longer is stopped (a hung fetch).
const GIT_TIMEOUT: Duration = Duration::from_secs(600);
/// How deep in a repo plugin folders are looked for.
const DEPTH: usize = 4;

/// One git operation at a time: clones are shared between plugins.
static LOCK: Mutex<()> = Mutex::new(());

/// Where a plugin came from (<plugin>/source.json).
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Source {
    pub url: String,
    /// Branch, tag or commit as typed; empty: the remote's default branch.
    #[serde(rename = "ref", default)]
    pub git_ref: String,
    /// The plugin's folder in the repo; empty: the repo's root.
    #[serde(default)]
    pub path: String,
    /// The commit installed.
    #[serde(default)]
    pub commit: String,
    /// What the ref is: branch, default (branch), tag or commit.
    #[serde(default)]
    pub kind: String,
    /// Asked for; only a branch follows it (see `auto`).
    #[serde(default)]
    pub auto_update: bool,
    /// The last check (RFC 3339).
    #[serde(default)]
    pub checked: String,
    /// Why the last check or update failed (the installed one keeps running).
    #[serde(default)]
    pub error: String,
    /// The error last shown as a notification (each is shown once).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub error_told: String,
}

impl Source {
    /// A tag or a commit: it never changes.
    pub fn pinned(&self) -> bool {
        matches!(self.kind.as_str(), "tag" | "commit")
    }

    /// Updated by the background check.
    pub fn auto(&self) -> bool {
        self.auto_update && !self.pinned()
    }
}

/// A plugin folder found in a repo.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Found {
    pub path: String,
    pub name: String,
    pub description: String,
}

/// What a repo holds at a ref.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Listing {
    pub url: String,
    #[serde(rename = "ref")]
    pub git_ref: String,
    pub kind: String,
    pub commit: String,
    pub plugins: Vec<Found>,
}

/// What an update did to one plugin.
#[derive(Serialize, Clone, Debug, Default)]
pub struct Outcome {
    pub name: String,
    pub from: String,
    pub to: String,
    /// Reinstalled (it needs a restart).
    pub changed: bool,
    pub error: String,
    /// A new error, to show as a notification.
    #[serde(skip)]
    pub tell: bool,
}

// ---------------------------------------------------------------- checks

/// A git URL awak takes: https, http, ssh, git or file URLs, scp-like
/// `user@host:path`, or a local folder (absolute). Refuses option-like
/// URLs, `<transport>::` ones (ext::) and https URLs with credentials
/// (git's credential helper keeps those, not awak).
pub fn check_url(url: &str) -> anyhow::Result<String> {
    let u = url.trim();
    if u.is_empty() {
        bail!("type a git URL");
    }
    if u.starts_with('-') {
        bail!("a git URL cannot start with -");
    }
    if u.chars().any(|c| c.is_control() || c.is_whitespace()) {
        bail!("a git URL has no spaces or control characters");
    }
    if u.contains("::") {
        bail!("<transport>::<address> URLs (such as ext::) are not allowed");
    }
    if let Some((scheme, rest)) = u.split_once("://") {
        let scheme = scheme.to_ascii_lowercase();
        if !matches!(scheme.as_str(), "https" | "http" | "ssh" | "git" | "file") {
            bail!("{scheme}:// is not a git URL awak takes (https, ssh, git or file)");
        }
        let authority = rest.split('/').next().unwrap_or("");
        if let Some((user, _)) = authority.rsplit_once('@') {
            if scheme.starts_with("http") {
                bail!("the URL holds credentials (before the @): remove them; git uses your credential helper or ssh keys");
            }
            if user.contains(':') {
                bail!("the URL holds a password: remove it; git uses your ssh keys");
            }
        }
        if rest.is_empty() {
            bail!("{u} has no host or path");
        }
        return Ok(u.to_string());
    }
    if Path::new(u).is_absolute() {
        return Ok(u.to_string());
    }
    // scp-like: [user@]host:path, no slash before the colon.
    if let Some((host, path)) = u.split_once(':') {
        let (user, host) = host.rsplit_once('@').unwrap_or(("", host));
        let word = |s: &str, extra: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || extra.contains(c));
        if (user.is_empty() || word(user, "._-")) && word(host, ".-") && !path.is_empty() && !path.starts_with('-') {
            return Ok(u.to_string());
        }
    }
    bail!("{u} is not a git URL (https://…, git@host:owner/repo, ssh://… or a folder's full path)")
}

/// A branch, tag or commit name; empty is the remote's default branch.
pub fn check_ref(r: &str) -> anyhow::Result<String> {
    let r = r.trim();
    if r.is_empty() {
        return Ok(String::new());
    }
    let ok = r.len() <= 200
        && !r.starts_with(['-', '/', '.'])
        && !r.ends_with(['/', '.'])
        && !r.contains("..")
        && !r.contains("//")
        && r.chars().all(|c| c.is_ascii_alphanumeric() || "._/-+".contains(c));
    if !ok {
        bail!("{r} is not a branch, tag or commit name");
    }
    Ok(r.to_string())
}

/// A folder inside the repo, as a relative path with / ("" is the root).
/// No `..`, no absolute paths, nothing in .git.
pub fn check_path(p: &str) -> anyhow::Result<String> {
    let p = p.trim().trim_matches('/');
    if p.is_empty() || p == "." {
        return Ok(String::new());
    }
    if p.contains('\\') || p.chars().any(char::is_control) {
        bail!("{p}: a folder in the repo, with / between names");
    }
    let mut parts = vec![];
    for c in Path::new(p).components() {
        match c {
            Component::Normal(n) if n != ".git" => parts.push(n.to_string_lossy().to_string()),
            Component::CurDir => {}
            _ => bail!("{p} is not a folder inside the repo"),
        }
    }
    Ok(parts.join("/"))
}

// ---------------------------------------------------------------- git

/// <data>/plugin-src/<first 12 hex of the URL's SHA-256>.
pub fn src_dir(data: &Path, url: &str) -> PathBuf {
    let h = sha2::Sha256::digest(url.as_bytes());
    let hex: String = h.iter().take(6).map(|b| format!("{b:02x}")).collect();
    data.join("plugin-src").join(hex)
}

/// Runs git (in `cwd`), returning its output; stderr in the error. No
/// prompts, no hooks, no ext:: transport, stopped after GIT_TIMEOUT.
fn git(cwd: &Path, envs: &[(&str, &Path)], args: &[&str]) -> anyhow::Result<String> {
    let mut c = std::process::Command::new("git");
    c.args(["-c", "protocol.ext.allow=never", "-c", "core.hooksPath=/dev/null", "-c", "advice.detachedHead=false"])
        .args(args)
        .current_dir(cwd)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_INTERACTIVE", "never")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    for (k, v) in envs {
        c.env(k, v);
    }
    let mut child = c.spawn().map_err(|e| anyhow!("git: {e} (is git installed?)"))?;
    let (mut out, mut err) = (child.stdout.take().unwrap(), child.stderr.take().unwrap());
    let o = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = out.read_to_string(&mut s);
        s
    });
    let e = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = err.read_to_string(&mut s);
        s
    });
    let t = Instant::now();
    let status = loop {
        if let Some(s) = child.try_wait()? {
            break s;
        }
        if t.elapsed() > GIT_TIMEOUT {
            let _ = child.kill();
            let _ = child.wait();
            bail!("git {} took too long", args.first().unwrap_or(&""));
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let (stdout, stderr) = (o.join().unwrap_or_default(), e.join().unwrap_or_default());
    if !status.success() {
        let msg = stderr.lines().filter(|l| !l.trim().is_empty() && !l.starts_with("hint:")).collect::<Vec<_>>().join(" · ");
        bail!("git {}: {}", args.first().unwrap_or(&""), crate::app::shorten(&msg, 400));
    }
    Ok(stdout)
}

/// The URL's clone (made on first use, without blobs where the server
/// allows: they come as needed).
fn clone(data: &Path, url: &str) -> anyhow::Result<PathBuf> {
    let base = src_dir(data, url);
    let repo = base.join("repo");
    if repo.join(".git").is_dir() {
        return Ok(repo);
    }
    std::fs::create_dir_all(&base)?;
    let tmp = base.join(format!("repo.new-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let tmp_s = tmp.display().to_string();
    if let Err(e) = git(&base, &[], &["clone", "--quiet", "--no-checkout", "--filter=blob:none", "--", url, &tmp_s]) {
        let _ = std::fs::remove_dir_all(&tmp);
        if !e.to_string().contains("filter") {
            return Err(e);
        }
        git(&base, &[], &["clone", "--quiet", "--no-checkout", "--", url, &tmp_s])?;
    }
    std::fs::rename(&tmp, &repo)?;
    std::fs::write(base.join("url"), url)?;
    Ok(repo)
}

fn fetch(repo: &Path) -> anyhow::Result<()> {
    git(repo, &[], &["fetch", "--quiet", "--prune", "--force", "--tags", "origin"])?;
    Ok(())
}

/// A revision's commit, if there is one.
fn rev(repo: &Path, r: &str) -> Option<String> {
    git(repo, &[], &["rev-parse", "--verify", "--quiet", "--end-of-options", &format!("{r}^{{commit}}")]).ok().map(|s| s.trim().to_string())
}

/// The tree id of a folder at a commit (the same id: the same files).
fn tree(repo: &Path, commit: &str, path: &str) -> Option<String> {
    git(repo, &[], &["rev-parse", "--verify", "--quiet", "--end-of-options", &format!("{commit}:{path}")]).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// A ref's commit and kind (branch, default, tag or commit), from the
/// fetched clone.
fn resolve(repo: &Path, r: &str) -> anyhow::Result<(String, &'static str)> {
    if r.is_empty() {
        git(repo, &[], &["remote", "set-head", "origin", "--auto"])?;
        return rev(repo, "refs/remotes/origin/HEAD").map(|c| (c, "default")).ok_or_else(|| anyhow!("the repo has no default branch"));
    }
    if let Some(c) = rev(repo, &format!("refs/remotes/origin/{r}")) {
        return Ok((c, "branch"));
    }
    if let Some(c) = rev(repo, &format!("refs/tags/{r}")) {
        return Ok((c, "tag"));
    }
    if r.len() >= 4 && r.chars().all(|c| c.is_ascii_hexdigit()) {
        if let Some(c) = rev(repo, r) {
            return Ok((c, "commit"));
        }
        // Not on a branch: a full SHA can be fetched by itself.
        if r.len() == 40 && git(repo, &[], &["fetch", "--quiet", "origin", "--", r]).is_ok()
            && let Some(c) = rev(repo, r) {
            return Ok((c, "commit"));
        }
    }
    bail!("no branch, tag or commit {r} in the repo")
}

/// Checks out `path` at `commit` into its work folder (only that folder;
/// what was there goes, except target/ folders) and returns the plugin's
/// folder in it. Refuses folders or symlinks that lead outside it.
fn checkout(repo: &Path, commit: &str, path: &str) -> anyhow::Result<PathBuf> {
    let slug = if path.is_empty() { "_root".to_string() } else { path.replace('/', "__") };
    let work = repo.parent().unwrap().join("work").join(&slug);
    std::fs::create_dir_all(&work)?;
    clear(&work)?;
    // An index of its own: the clone's checkout and the other folders' are untouched.
    let index = repo.join(".git").join(format!("awak-index-{slug}"));
    let _ = std::fs::remove_file(&index);
    let gitdir = repo.join(".git").display().to_string();
    let worktree = work.display().to_string();
    let spec = if path.is_empty() { "." } else { path };
    let r = git(&work, &[("GIT_INDEX_FILE", &index)], &["--literal-pathspecs", "--git-dir", &gitdir, "--work-tree", &worktree, "checkout", "--force", commit, "--", spec]);
    let _ = std::fs::remove_file(&index);
    r.map_err(|e| if e.to_string().contains("did not match") { anyhow!("no folder {path} at {}", &commit[..commit.len().min(10)]) } else { e })?;
    let root = std::fs::canonicalize(&work)?;
    let folder = std::fs::canonicalize(work.join(spec)).map_err(|_| anyhow!("no folder {path} in the repo"))?;
    if !folder.starts_with(&root) || !folder.is_dir() {
        bail!("{path} leads outside the repo");
    }
    no_escape(&root, &folder, 0)?;
    Ok(folder)
}

/// Empties a work folder, keeping target/ folders (build caches).
fn clear(dir: &Path) -> anyhow::Result<()> {
    for e in std::fs::read_dir(dir)?.flatten() {
        let p = e.path();
        let ft = e.file_type()?;
        if ft.is_dir() {
            if e.file_name() != "target" {
                clear(&p)?;
                let _ = std::fs::remove_dir(&p);
            }
        } else {
            std::fs::remove_file(&p)?;
        }
    }
    Ok(())
}

/// No symlink in `dir` points outside `root`.
fn no_escape(root: &Path, dir: &Path, depth: usize) -> anyhow::Result<()> {
    if depth > 12 {
        return Ok(());
    }
    for e in std::fs::read_dir(dir)?.flatten() {
        let p = e.path();
        let ft = e.file_type()?;
        if ft.is_symlink() {
            let to = std::fs::canonicalize(&p).ok();
            if !to.as_ref().is_some_and(|t| t.starts_with(root)) {
                bail!("{} links outside the repo", p.strip_prefix(root).unwrap_or(&p).display());
            }
        } else if ft.is_dir() && e.file_name() != "target" {
            no_escape(root, &p, depth + 1)?;
        }
    }
    Ok(())
}

// ---------------------------------------------------------------- finding

/// The plugin folders (with a plugin.json) in a repo at a ref, up to
/// DEPTH folders deep, skipping .git, target and node_modules.
pub fn find(data: &Path, url: &str, r: &str) -> anyhow::Result<Listing> {
    let (url, r) = (check_url(url)?, check_ref(r)?);
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let repo = clone(data, &url)?;
    fetch(&repo)?;
    let (commit, kind) = resolve(&repo, &r)?;
    let files = git(&repo, &[], &["ls-tree", "-r", "-z", "--name-only", "--full-tree", &commit])?;
    let mut plugins = vec![];
    for f in files.split('\0').filter(|f| *f == "plugin.json" || f.ends_with("/plugin.json")) {
        let dir = f.strip_suffix("plugin.json").unwrap_or("").trim_end_matches('/');
        let parts: Vec<&str> = if dir.is_empty() { vec![] } else { dir.split('/').collect() };
        if parts.len() > DEPTH || parts.iter().any(|p| matches!(*p, ".git" | "target" | "node_modules")) {
            continue;
        }
        let (name, description) = match git(&repo, &[], &["cat-file", "blob", &format!("{commit}:{f}")]).map(|t| serde_json::from_str::<serde_json::Value>(&t)) {
            Ok(Ok(m)) => (m["name"].as_str().unwrap_or("").to_string(), m["description"].as_str().unwrap_or("").to_string()),
            Ok(Err(e)) => (String::new(), format!("plugin.json: {e}")),
            Err(e) => (String::new(), e.to_string()),
        };
        plugins.push(Found { path: dir.to_string(), name, description });
        if plugins.len() >= 200 {
            break;
        }
    }
    plugins.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(Listing { url, git_ref: r, kind: kind.into(), commit, plugins })
}

// ---------------------------------------------------------------- installing

pub fn source_path(plugin_dir: &Path) -> PathBuf {
    plugin_dir.join("source.json")
}

/// A plugin's source, if it came from git.
pub fn load(plugin_dir: &Path) -> Option<Source> {
    std::fs::read_to_string(source_path(plugin_dir)).ok().and_then(|s| serde_json::from_str(&s).ok())
}

fn save(plugin_dir: &Path, s: &Source) -> anyhow::Result<()> {
    std::fs::write(source_path(plugin_dir), serde_json::to_string_pretty(s)?)?;
    Ok(())
}

fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

/// Checks out one folder at `commit` and installs it (plugins::install).
fn install_at(data: &Path, repo: &Path, commit: &str, path: &str) -> anyhow::Result<(String, PathBuf)> {
    let folder = checkout(repo, commit, path)?;
    crate::plugins::install(data, &folder, false)
}

/// Installs plugin folders from a repo at a ref (all at the same commit)
/// and records their source. No folder: the repo's root if it is a
/// plugin, else its only plugin. Returns the plugins' names and folders.
pub fn install(data: &Path, url: &str, r: &str, paths: &[String], auto_update: bool) -> anyhow::Result<Vec<(String, PathBuf)>> {
    let mut paths: Vec<String> = paths.iter().map(|p| check_path(p)).collect::<anyhow::Result<_>>()?;
    if paths.is_empty() {
        let l = find(data, url, r)?;
        match l.plugins.as_slice() {
            [] => bail!("no plugin.json in the repo"),
            [one] => paths.push(one.path.clone()),
            many if many.iter().any(|f| f.path.is_empty()) => paths.push(String::new()),
            many => bail!("the repo holds several plugins; pick folders: {}", many.iter().map(|f| f.path.as_str()).collect::<Vec<_>>().join(", ")),
        }
    }
    let (url, r) = (check_url(url)?, check_ref(r)?);
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let repo = clone(data, &url)?;
    fetch(&repo)?;
    let (commit, kind) = resolve(&repo, &r)?;
    let mut done: Vec<(String, PathBuf)> = vec![];
    for path in paths {
        let (name, dest) = install_at(data, &repo, &commit, &path).map_err(|e| anyhow!("{}: {e}", if path.is_empty() { "the repo's root" } else { &path }))?;
        if done.iter().any(|(n, _)| *n == name) {
            bail!("two folders hold the plugin {name}");
        }
        let s = Source { url: url.clone(), git_ref: r.clone(), path, commit: commit.clone(), kind: kind.into(), auto_update, checked: now(), ..Source::default() };
        save(&dest, &s)?;
        done.push((name, dest));
    }
    Ok(done)
}

/// Fetches a plugin's repo (once per `fetched`) and reinstalls it when its
/// ref has a new commit, or always with `force`. A failure is recorded in
/// its source; the installed one stays.
pub fn update_one(data: &Path, name: &str, force: bool, fetched: &mut HashSet<PathBuf>) -> anyhow::Result<Outcome> {
    let dest = crate::plugins::dir(data).join(name);
    let mut s = load(&dest).ok_or_else(|| anyhow!("{name} was not installed from git"))?;
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut o = Outcome { name: name.to_string(), from: s.commit.clone(), to: s.commit.clone(), ..Outcome::default() };
    let r = (|| -> anyhow::Result<bool> {
        let repo = clone(data, &s.url)?;
        if fetched.insert(repo.clone()) {
            fetch(&repo)?;
        }
        let (commit, kind) = resolve(&repo, &s.git_ref)?;
        s.kind = kind.into();
        if commit == s.commit && !force {
            return Ok(false);
        }
        // Another folder changed: the new commit, nothing to reinstall.
        if !force && tree(&repo, &s.commit, &s.path).is_some_and(|t| Some(t) == tree(&repo, &commit, &s.path)) {
            (o.to, s.commit) = (commit.clone(), commit);
            return Ok(false);
        }
        let (got, _) = install_at(data, &repo, &commit, &s.path)?;
        if got != name {
            bail!("the folder now holds the plugin {got}, not {name}");
        }
        o.to = commit.clone();
        s.commit = commit;
        Ok(true)
    })();
    s.checked = now();
    match r {
        Ok(changed) => {
            o.changed = changed;
            s.error.clear();
            s.error_told.clear();
        }
        Err(e) => {
            s.error = e.to_string();
            o.error = s.error.clone();
            o.tell = s.error_told != s.error;
            s.error_told = s.error.clone();
        }
    }
    save(&dest, &s)?;
    Ok(o)
}

/// Switches a plugin to another ref and/or turns auto update on or off.
/// A new ref is installed at once (nothing changes if that fails).
pub fn set_source(data: &Path, name: &str, new_ref: Option<&str>, auto: Option<bool>) -> anyhow::Result<Outcome> {
    let dest = crate::plugins::dir(data).join(name);
    let mut s = load(&dest).ok_or_else(|| anyhow!("{name} was not installed from git"))?;
    let mut o = Outcome { name: name.to_string(), from: s.commit.clone(), to: s.commit.clone(), ..Outcome::default() };
    if let Some(a) = auto {
        s.auto_update = a;
    }
    if let Some(r) = new_ref.map(check_ref).transpose()?.filter(|r| *r != s.git_ref) {
        let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let repo = clone(data, &s.url)?;
        fetch(&repo)?;
        let (commit, kind) = resolve(&repo, &r)?;
        if commit != s.commit {
            let (got, _) = install_at(data, &repo, &commit, &s.path)?;
            if got != name {
                bail!("{r} holds the plugin {got} there, not {name}");
            }
            o.changed = true;
        }
        let was_pinned = s.pinned();
        (s.git_ref, s.kind, s.commit, s.checked) = (r, kind.into(), commit.clone(), now());
        // From a pinned ref to a branch: follow it, unless turned off here.
        if was_pinned && !s.pinned() && auto.is_none() {
            s.auto_update = true;
        }
        s.error.clear();
        s.error_told.clear();
        o.to = commit;
    }
    save(&dest, &s)?;
    Ok(o)
}

/// The installed plugins from git, by name.
pub fn sources(data: &Path) -> Vec<(String, Source)> {
    let mut out = vec![];
    for e in std::fs::read_dir(crate::plugins::dir(data)).into_iter().flatten().flatten() {
        if let Some(s) = load(&e.path()) {
            out.push((e.file_name().to_string_lossy().to_string(), s));
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// Deletes the clones no installed plugin uses.
pub fn prune(data: &Path) {
    let used: HashSet<PathBuf> = sources(data).iter().map(|(_, s)| src_dir(data, &s.url)).collect();
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    for e in std::fs::read_dir(data.join("plugin-src")).into_iter().flatten().flatten() {
        if !used.contains(&e.path()) {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

// ---------------------------------------------------------------- in the app

/// Updates these plugins (each repo fetched once), restarts the ones
/// reinstalled and shows each new error once.
pub async fn update(app: &Shared, names: Vec<String>, force: bool) -> Vec<Outcome> {
    crate::plugins::set_updating(app, &names, true);
    let data = app.data.clone();
    let list = names.clone();
    let outs = tokio::task::spawn_blocking(move || {
        let mut fetched = HashSet::new();
        list.iter()
            .map(|n| update_one(&data, n, force, &mut fetched).unwrap_or_else(|e| Outcome { name: n.clone(), error: e.to_string(), ..Outcome::default() }))
            .collect::<Vec<_>>()
    })
    .await
    .unwrap_or_default();
    crate::plugins::set_updating(app, &names, false);
    for o in &outs {
        if o.changed
            && let Err(e) = crate::plugins::restart(app, &o.name).await {
            tracing::warn!("plugin {}: {e}", o.name);
        }
        if o.tell {
            app.notify(None, format!("Plugin {}: update failed", o.name), format!("{} (the installed version keeps running)", o.error));
        }
        crate::plugins::refresh_source(app, &o.name);
    }
    outs
}

/// Changes a plugin's ref or auto update (set_source), restarting it when
/// a new commit was installed.
pub async fn change(app: &Shared, name: &str, new_ref: Option<String>, auto: Option<bool>) -> anyhow::Result<Outcome> {
    let (data, n) = (app.data.clone(), name.to_string());
    crate::plugins::set_updating(app, std::slice::from_ref(&n), true);
    let r = tokio::task::spawn_blocking(move || set_source(&data, &n, new_ref.as_deref(), auto)).await;
    crate::plugins::set_updating(app, &[name.to_string()], false);
    let o = r??;
    if o.changed {
        crate::plugins::restart(app, name).await?;
    }
    crate::plugins::refresh_source(app, name);
    Ok(o)
}

/// Installs from a repo and starts the plugins.
pub async fn install_and_start(app: &Shared, url: String, r: String, paths: Vec<String>, auto_update: bool) -> anyhow::Result<Vec<String>> {
    let data = app.data.clone();
    let done = tokio::task::spawn_blocking(move || install(&data, &url, &r, &paths, auto_update)).await??;
    for (_, dest) in &done {
        crate::plugins::start(app, dest).await?;
    }
    Ok(done.into_iter().map(|(n, _)| n).collect())
}

/// Plugins with auto update on: checked a minute after start, then every
/// few hours.
pub async fn run(app: Shared) {
    tokio::time::sleep(Duration::from_secs(60)).await;
    loop {
        let names: Vec<String> = sources(&app.data).into_iter().filter(|(_, s)| s.auto()).map(|(n, _)| n).collect();
        if !names.is_empty() {
            for o in update(&app, names, false).await {
                if o.changed {
                    tracing::info!("plugin {}: updated to {}", o.name, &o.to[..o.to.len().min(10)]);
                }
            }
        }
        tokio::time::sleep(EVERY).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Out;
    use crate::plugins::views;

    /// A plugin with no build: a shell script that answers `initialize`
    /// with the version in its folder's `version` file.
    const RUN: &str = r#"#!/bin/sh
v=$(cat version 2>/dev/null)
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{"protocol":"awak-plugin/1","version":"%s","contributes":{}}}\n' "$id" "$v" ;;
    *'"method":"shutdown"'*) exit 0 ;;
    *) [ -n "$id" ] && printf '{"jsonrpc":"2.0","id":%s,"result":{}}\n' "$id" ;;
  esac
done
"#;

    /// git in the fixture repo, with an identity and no signing or hooks.
    fn g(dir: &Path, args: &[&str]) -> String {
        let out = std::process::Command::new("git")
            .args(["-c", "user.name=Test", "-c", "user.email=test@example.com", "-c", "commit.gpgsign=false", "-c", "tag.gpgsign=false", "-c", "core.hooksPath=/dev/null"])
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    fn plugin_files(dir: &Path, name: &str, version: &str) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join("plugin.json"), serde_json::json!({"name": name, "command": "./run.sh", "description": format!("The {name} test plugin")}).to_string()).unwrap();
        std::fs::write(dir.join("run.sh"), RUN).unwrap();
        std::fs::set_permissions(dir.join("run.sh"), std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(dir.join("version"), version).unwrap();
    }

    fn commit(repo: &Path, msg: &str) -> String {
        g(repo, &["add", "-A"]);
        g(repo, &["commit", "-q", "-m", msg]);
        g(repo, &["rev-parse", "HEAD"])
    }

    fn version(app: &Shared, name: &str) -> String {
        views(app).iter().find(|v| v.name == name && v.status == "running").and_then(|v| v.info["version"].as_str().map(str::to_string)).unwrap_or_default()
    }

    async fn wait_version(app: &Shared, name: &str, want: &str) {
        let t = Instant::now();
        while version(app, name) != want {
            assert!(t.elapsed() < Duration::from_secs(20), "{name} at version {want}: {:?}", views(app));
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// The background check's choice: the plugins that follow a branch.
    async fn check(app: &Shared) -> Vec<Outcome> {
        let names = sources(&app.data).into_iter().filter(|(_, s)| s.auto()).map(|(n, _)| n).collect();
        update(app, names, false).await
    }

    fn src(data: &Path, name: &str) -> Source {
        load(&crate::plugins::dir(data).join(name)).unwrap()
    }

    #[test]
    fn urls_refs_and_paths() {
        for ok in ["https://example.com/acme/plugins.git", "git@example.com:acme/plugins.git", "example.com:acme/plugins", "ssh://git@example.com/acme/plugins.git", "file:///srv/plugins", "/srv/git/plugins"] {
            assert_eq!(check_url(ok).unwrap(), ok);
        }
        for bad in [
            "",
            "-oProxyCommand=touch /tmp/x",
            "--upload-pack=touch /tmp/x",
            "ext::sh -c touch% /tmp/x",
            "fd::3",
            "https://user:secret@example.com/acme/plugins.git",
            "https://token@example.com/acme/plugins.git",
            "ssh://git:secret@example.com/acme/plugins.git",
            "ftp://example.com/plugins",
            "plugins",
            "example.com:-oProxyCommand=x",
        ] {
            assert!(check_url(bad).is_err(), "{bad} is refused");
        }
        assert!(!check_url("https://user:secret@example.com/r").unwrap_err().to_string().contains("secret"), "the error does not repeat it");
        for (r, want) in [("", ""), ("main", "main"), (" feature/x ", "feature/x"), ("v1.2.0", "v1.2.0"), ("abc1234", "abc1234")] {
            assert_eq!(check_ref(r).unwrap(), want);
        }
        for bad in ["-x", "--upload-pack=x", "a..b", "a b", "@{-1}", "HEAD~1", "/main", "main/", "x:y"] {
            assert!(check_ref(bad).is_err(), "{bad} is refused");
        }
        for (p, want) in [("", ""), (".", ""), ("plugins/hello", "plugins/hello"), ("/plugins/hello/", "plugins/hello"), ("./a/./b", "a/b")] {
            assert_eq!(check_path(p).unwrap(), want);
        }
        for bad in ["../x", "a/../../x", "a/..", ".git", "a/.git/hooks", "a\\b"] {
            assert!(check_path(bad).is_err(), "{bad} is refused");
        }
    }

    /// A folder or a file that links outside the repo is not installed.
    #[test]
    fn symlinks_out_of_the_repo() {
        let base = crate::test_dir().join(format!("awak-git-links-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let repo = base.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        g(&repo, &["init", "-q", "-b", "main"]);
        plugin_files(&repo.join("plugins/ok"), "ok", "1");
        // A folder that is a link out of the repo, and a plugin whose program links to a file outside.
        std::os::unix::fs::symlink("../../..", repo.join("plugins/evil")).unwrap();
        plugin_files(&repo.join("plugins/sneaky"), "sneaky", "1");
        std::fs::remove_file(repo.join("plugins/sneaky/version")).unwrap();
        std::os::unix::fs::symlink("/etc/hostname", repo.join("plugins/sneaky/version")).unwrap();
        commit(&repo, "links");
        let (data, url) = (base.join("data"), repo.display().to_string());
        let l = find(&data, &url, "main").unwrap();
        assert_eq!(l.plugins.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(), ["plugins/ok", "plugins/sneaky"]);
        let e = install(&data, &url, "main", &["plugins/evil".into()], true).unwrap_err().to_string();
        assert!(e.contains("outside") || e.contains("no folder"), "{e}");
        let e = install(&data, &url, "main", &["plugins/sneaky".into()], true).unwrap_err().to_string();
        assert!(e.contains("links outside"), "{e}");
        assert!(install(&data, &url, "main", &["../repo/plugins/ok".into()], true).is_err());
        assert!(!crate::plugins::dir(&data).join("sneaky").exists(), "nothing installed");
        let done = install(&data, &url, "main", &["plugins/ok".into()], true).unwrap();
        assert_eq!(done[0].0, "ok");
        assert!(install(&data, &url, "no-such-branch", &["plugins/ok".into()], true).unwrap_err().to_string().contains("no branch, tag or commit"));
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Find, install at a branch, a commit and a tag; updates: a new commit
    /// on the branch (reinstalled, restarted), a pinned commit (never), auto
    /// update off (only on Reload), a forced Reload, a failed build (the old
    /// one keeps running, the error shown once), two plugins sharing a clone.
    #[tokio::test(flavor = "multi_thread")]
    async fn install_and_update_from_git() {
        let base = crate::test_dir().join(format!("awak-git-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let repo = base.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        g(&repo, &["init", "-q", "-b", "main"]);
        plugin_files(&repo.join("plugins/hello"), "hello", "1");
        plugin_files(&repo.join("plugins/echo"), "echo", "1");
        std::fs::write(repo.join("README.md"), "Test plugins\n").unwrap();
        let c1 = commit(&repo, "first");
        g(&repo, &["tag", "-a", "v1", "-m", "v1"]);
        g(&repo, &["checkout", "-q", "-b", "next"]);
        std::fs::write(repo.join("plugins/hello/version"), "next").unwrap();
        let c_next = commit(&repo, "next");
        g(&repo, &["checkout", "-q", "main"]);
        let (data, url) = (base.join("data"), repo.display().to_string());

        // Find: both folders, with names and descriptions.
        let l = find(&data, &url, "").unwrap();
        assert_eq!((l.kind.as_str(), l.commit.as_str()), ("default", c1.as_str()));
        let got: Vec<(&str, &str)> = l.plugins.iter().map(|f| (f.path.as_str(), f.name.as_str())).collect();
        assert_eq!(got, [("plugins/echo", "echo"), ("plugins/hello", "hello")]);
        assert_eq!(l.plugins[1].description, "The hello test plugin");
        let l = find(&data, &url, "next").unwrap();
        assert_eq!((l.kind.as_str(), l.commit.as_str()), ("branch", c_next.as_str()));

        // hello at the branch main; echo at a commit (short SHA): pinned.
        let done = install(&data, &url, "main", &["plugins/hello".into()], true).unwrap();
        assert_eq!(done[0].0, "hello");
        let s = src(&data, "hello");
        assert_eq!((s.url.as_str(), s.git_ref.as_str(), s.path.as_str(), s.commit.as_str(), s.kind.as_str()), (url.as_str(), "main", "plugins/hello", c1.as_str(), "branch"));
        assert!(s.auto() && !s.checked.is_empty() && s.error.is_empty());
        install(&data, &url, &c1[..8], &["plugins/echo".into()], true).unwrap();
        let s = src(&data, "echo");
        assert_eq!((s.kind.as_str(), s.commit.as_str()), ("commit", c1.as_str()));
        assert!(s.pinned() && !s.auto(), "a commit never changes");
        assert_eq!(std::fs::read_dir(data.join("plugin-src")).unwrap().count(), 1, "one clone for the repo");

        let app = std::sync::Arc::new(crate::app::App::load(data.clone(), "claude".into(), String::new()).unwrap());
        crate::plugins::start_all(app.clone()).await;
        wait_version(&app, "hello", "1").await;
        wait_version(&app, "echo", "1").await;
        assert_eq!(views(&app).iter().find(|v| v.name == "hello").unwrap().source.as_ref().unwrap().commit, c1, "the UI sees the source");

        // A new commit on main: hello is reinstalled and restarted; echo (pinned) stays.
        std::fs::write(repo.join("plugins/hello/version"), "2").unwrap();
        std::fs::write(repo.join("plugins/echo/version"), "2").unwrap();
        let c2 = commit(&repo, "two");
        let outs = check(&app).await;
        assert_eq!(outs.len(), 1);
        assert!(outs[0].changed && outs[0].name == "hello" && outs[0].from == c1 && outs[0].to == c2, "{outs:?}");
        wait_version(&app, "hello", "2").await;
        assert_eq!((version(&app, "echo"), src(&data, "echo").commit), ("1".to_string(), c1.clone()));
        assert!(!update(&app, vec!["echo".into()], false).await[0].changed, "pinned: nothing new");

        // echo: to the tag v1 (same commit), then to the branch main (follows it now).
        let o = change(&app, "echo", Some("v1".into()), None).await.unwrap();
        assert!(!o.changed && src(&data, "echo").kind == "tag");
        let o = change(&app, "echo", Some("main".into()), None).await.unwrap();
        assert!(o.changed && o.to == c2);
        assert!(src(&data, "echo").auto(), "a branch after a pin: auto update on");
        wait_version(&app, "echo", "2").await;
        assert!(change(&app, "echo", Some("no-such-branch".into()), None).await.is_err());
        assert_eq!(src(&data, "echo").git_ref, "main", "a bad ref changes nothing");

        // One repo, two plugins: one fetch, both updated.
        std::fs::write(repo.join("plugins/hello/version"), "3").unwrap();
        std::fs::write(repo.join("plugins/echo/version"), "3").unwrap();
        let c3 = commit(&repo, "three");
        let outs = check(&app).await;
        assert!(outs.len() == 2 && outs.iter().all(|o| o.changed && o.to == c3), "{outs:?}");
        wait_version(&app, "hello", "3").await;
        wait_version(&app, "echo", "3").await;

        // A commit that changes only hello: echo records it, not reinstalled.
        std::fs::write(repo.join("plugins/hello/version"), "3b").unwrap();
        let c3b = commit(&repo, "hello only");
        let outs = check(&app).await;
        let echo = outs.iter().find(|o| o.name == "echo").unwrap();
        assert!(!echo.changed && echo.to == c3b && src(&data, "echo").commit == c3b, "{outs:?}");
        assert!(outs.iter().any(|o| o.name == "hello" && o.changed));
        wait_version(&app, "hello", "3b").await;
        let c3 = c3b;

        // Auto update off: the check leaves hello alone; Reload installs it.
        change(&app, "hello", None, Some(false)).await.unwrap();
        std::fs::write(repo.join("plugins/hello/version"), "4").unwrap();
        let c4 = commit(&repo, "four");
        let outs = check(&app).await;
        assert!(outs.iter().all(|o| o.name == "echo"), "{outs:?}");
        assert_eq!((version(&app, "hello"), src(&data, "hello").commit), ("3b".to_string(), c3.clone()));
        let o = update(&app, vec!["hello".into()], false).await.pop().unwrap();
        assert!(o.changed && o.to == c4);
        wait_version(&app, "hello", "4").await;

        // Reload with force: reinstalled at the same commit.
        let dest = crate::plugins::dir(&data).join("hello");
        std::fs::write(dest.join("version"), "tampered").unwrap();
        assert!(!update(&app, vec!["hello".into()], false).await[0].changed);
        let o = update(&app, vec!["hello".into()], true).await.pop().unwrap();
        assert!(o.changed && o.from == c4 && o.to == c4, "{o:?}");
        assert_eq!(std::fs::read_to_string(dest.join("version")).unwrap(), "4");

        // A broken commit: not installed, the old one runs, the error is recorded and shown once.
        let mut bus = app.tx.subscribe();
        std::fs::write(repo.join("plugins/hello/plugin.json"), "{ not json").unwrap();
        commit(&repo, "broken");
        let o = update(&app, vec!["hello".into()], false).await.pop().unwrap();
        assert!(!o.changed && o.error.contains("plugin.json"), "{o:?}");
        let s = src(&data, "hello");
        assert_eq!(s.commit, c4);
        assert!(s.error.contains("plugin.json"));
        assert_eq!(views(&app).iter().find(|v| v.name == "hello").unwrap().source.as_ref().unwrap().error, s.error, "shown in Settings");
        wait_version(&app, "hello", "4").await;
        update(&app, vec!["hello".into()], false).await;
        let mut told = 0;
        loop {
            match bus.try_recv() {
                Ok(Out::Notify { title, .. }) if title.contains("hello") => told += 1,
                Ok(_) | Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_)) => {}
                Err(_) => break,
            }
        }
        assert_eq!(told, 1, "the error is a notification once");

        // At a tag: pinned, whatever was asked.
        let data2 = base.join("data2");
        install(&data2, &url, "v1", &["plugins/echo".into()], true).unwrap();
        let s = src(&data2, "echo");
        assert!(s.kind == "tag" && s.commit == c1 && !s.auto());

        // Removing both: the clone goes too.
        crate::plugins::remove(&app, "hello").unwrap();
        assert_eq!(std::fs::read_dir(data.join("plugin-src")).unwrap().count(), 1, "echo still uses it");
        crate::plugins::remove(&app, "echo").unwrap();
        assert_eq!(std::fs::read_dir(data.join("plugin-src")).unwrap().count(), 0);
        let _ = std::fs::remove_dir_all(&base);
    }
}
