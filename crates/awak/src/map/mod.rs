//! The project map: what a repository defines and where, kept in one
//! SQLite file per repository (`maps/` in awak's data folder), built by
//! code alone (tree-sitter, git, the project's own files; no AI). Agents
//! reach it through awak's MCP server (`find_symbol`, `outline`,
//! `who_uses`, `project_map`) and a short brief at the start of each chat,
//! so a project they meet again is not read from scratch every time.
//!
//! Kept up to date incrementally: each file's content hash is stored, and
//! only files git says changed (or, outside git, whose size or time
//! changed) are read again.

pub mod answer;
pub mod facts;
pub mod lang;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant, UNIX_EPOCH};

use anyhow::{Context, anyhow};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// Bump when the tables or what goes in them change: the map is rebuilt.
const SCHEMA: &str = "1";
/// How long a map is trusted before checking the folder for changes.
const FRESH: Duration = Duration::from_secs(30);

/// Repositories being built or updated now (one at a time each).
static BUILDING: Mutex<Option<HashSet<PathBuf>>> = Mutex::new(None);
/// When each repository was last checked for changes.
static CHECKED: Mutex<Option<HashMap<PathBuf, Instant>>> = Mutex::new(None);
/// Folder → its repository root (git asked once per folder).
static ROOTS: Mutex<Option<HashMap<PathBuf, Option<PathBuf>>>> = Mutex::new(None);

/// The repository a folder belongs to: its git top level, else the folder
/// itself. None for the home folder and the file system root (too broad).
pub fn root_of(dir: &Path) -> Option<PathBuf> {
    let dir = std::fs::canonicalize(dir).ok()?;
    if let Some(r) = ROOTS.lock().unwrap().get_or_insert_default().get(&dir) {
        return r.clone();
    }
    let top = git(&dir, &["rev-parse", "--show-toplevel"]).map(|s| PathBuf::from(s.trim())).filter(|p| p.is_dir());
    let root = top.unwrap_or_else(|| dir.clone());
    let home = std::env::var_os("HOME").and_then(|h| std::fs::canonicalize(h).ok());
    let root = (root.parent().is_some() && Some(&root) != home.as_ref()).then_some(root);
    ROOTS.lock().unwrap().get_or_insert_default().insert(dir, root.clone());
    root
}

/// Where a repository's map is kept: named after its folder, plus a short
/// hash of the full path so two `api` folders do not share one.
pub fn db_path(data: &Path, root: &Path) -> PathBuf {
    let name: String = root
        .file_name()
        .map(|n| n.to_string_lossy().chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect())
        .unwrap_or_else(|| "root".into());
    let hash = hex(&Sha256::digest(root.display().to_string().as_bytes())[..4]);
    data.join("maps").join(format!("{name}-{hash}.db"))
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Runs git there, without taking its optional locks (`git status` would
/// otherwise refresh the index and could get in the way of the user's own git).
fn git(dir: &Path, args: &[&str]) -> Option<String> {
    let out = std::process::Command::new("git")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .arg("-C")
        .arg(dir)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Which of these paths git ignores (and does not track).
fn ignored_by_git(root: &Path, paths: &HashSet<String>) -> HashSet<String> {
    use std::io::Write;
    if paths.is_empty() {
        return HashSet::new();
    }
    let child = std::process::Command::new("git")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .arg("-C")
        .arg(root)
        .args(["check-ignore", "--stdin", "-z"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn();
    let Ok(mut child) = child else { return HashSet::new() };
    if let Some(mut input) = child.stdin.take() {
        let list: Vec<&str> = paths.iter().map(String::as_str).collect();
        let _ = input.write_all(list.join("\0").as_bytes());
        let _ = input.write_all(b"\0");
    }
    let Ok(out) = child.wait_with_output() else { return HashSet::new() };
    String::from_utf8_lossy(&out.stdout).split('\0').filter(|p| !p.is_empty()).map(str::to_string).collect()
}

pub fn open(db: &Path) -> rusqlite::Result<Connection> {
    if let Some(d) = db.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let c = Connection::open(db)?;
    c.busy_timeout(Duration::from_secs(10))?;
    c.execute_batch(
        "PRAGMA journal_mode = WAL;
        PRAGMA synchronous = NORMAL;
        CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL) WITHOUT ROWID;
        CREATE TABLE IF NOT EXISTS files (
            path TEXT PRIMARY KEY, hash TEXT NOT NULL, size INTEGER NOT NULL, mtime INTEGER NOT NULL,
            lang TEXT NOT NULL, lines INTEGER NOT NULL, doc TEXT NOT NULL
        ) WITHOUT ROWID;
        CREATE TABLE IF NOT EXISTS symbols (
            file TEXT NOT NULL, name TEXT NOT NULL, lname TEXT NOT NULL, kind TEXT NOT NULL,
            start INTEGER NOT NULL, end INTEGER NOT NULL, sig TEXT NOT NULL, doc TEXT NOT NULL, parent TEXT
        );
        CREATE INDEX IF NOT EXISTS symbols_lname ON symbols (lname);
        CREATE INDEX IF NOT EXISTS symbols_file ON symbols (file);
        CREATE TABLE IF NOT EXISTS refs (file TEXT NOT NULL, name TEXT NOT NULL, line INTEGER NOT NULL);
        CREATE INDEX IF NOT EXISTS refs_name ON refs (name);
        CREATE INDEX IF NOT EXISTS refs_file ON refs (file);
        CREATE TABLE IF NOT EXISTS imports (
            file TEXT NOT NULL, module TEXT NOT NULL, line INTEGER NOT NULL, child INTEGER NOT NULL, target TEXT
        );
        CREATE INDEX IF NOT EXISTS imports_file ON imports (file);
        CREATE INDEX IF NOT EXISTS imports_target ON imports (target);",
    )?;
    Ok(c)
}

pub fn meta(c: &Connection, key: &str) -> Option<String> {
    c.query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0)).optional().ok().flatten()
}

fn set_meta(c: &Connection, key: &str, value: &str) -> rusqlite::Result<()> {
    c.execute("INSERT OR REPLACE INTO meta (key, value) VALUES (?1, ?2)", params![key, value]).map(|_| ())
}

/// What one update did.
#[derive(Debug, Default, Clone, serde::Serialize)]
pub struct Report {
    pub root: String,
    /// Read every file's size and time (first build, outside git, daily).
    pub full: bool,
    pub files: usize,
    /// Files read and parsed again.
    pub parsed: usize,
    pub removed: usize,
    pub symbols: usize,
    pub ms: u128,
    pub truncated: bool,
}

/// A file as it is on disk now.
struct Seen {
    size: u64,
    mtime: i64,
}

struct Stored {
    hash: String,
    size: u64,
    mtime: i64,
}

/// A file read for the map.
struct Read {
    rel: String,
    hash: String,
    size: u64,
    mtime: i64,
    lines: usize,
    parsed: Option<lang::Parsed>,
    lang: &'static str,
    /// Not text (NUL bytes, not UTF-8): left out of the map.
    binary: bool,
    script_doc: String,
}

fn mtime_of(md: &std::fs::Metadata) -> i64 {
    md.modified().ok().and_then(|m| m.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_nanos() as i64).unwrap_or(0)
}

/// A path inside the repository awak leaves out: hidden folders and files,
/// dependencies and build output (the same rules as the search index).
fn skipped(rel: &str) -> bool {
    rel.split('/').any(|part| part.starts_with('.') || crate::rag::skip_dir(part))
}

/// Builds the map, or brings it up to date, now. Blocks: call it off the
/// async runtime. Another build of the same repository running: returns
/// at once with `files: 0`.
pub fn update(data: &Path, root: &Path) -> anyhow::Result<Report> {
    if !BUILDING.lock().unwrap().get_or_insert_default().insert(root.to_path_buf()) {
        return Ok(Report { root: root.display().to_string(), ..Report::default() });
    }
    let r = update_locked(data, root);
    BUILDING.lock().unwrap().get_or_insert_default().remove(root);
    CHECKED.lock().unwrap().get_or_insert_default().insert(root.to_path_buf(), Instant::now());
    if let Ok(r) = &r
        && r.parsed + r.removed > 0
    {
        tracing::info!("map of {}: {} files, {} read again, {} gone, in {} ms", r.root, r.files, r.parsed, r.removed, r.ms);
    }
    r
}

fn update_locked(data: &Path, root: &Path) -> anyhow::Result<Report> {
    let started = Instant::now();
    let path = db_path(data, root);
    let mut c = open(&path)?;
    if meta(&c, "schema").is_some_and(|s| s != SCHEMA) {
        drop(c);
        let _ = std::fs::remove_file(&path);
        c = open(&path)?;
    }
    let stored: HashMap<String, Stored> = {
        let mut q = c.prepare("SELECT path, hash, size, mtime FROM files")?;
        q.query_map([], |r| Ok((r.get::<_, String>(0)?, Stored { hash: r.get(1)?, size: r.get::<_, i64>(2)? as u64, mtime: r.get(3)? })))?
            .collect::<rusqlite::Result<_>>()?
    };
    let today = chrono::Local::now().format("%Y-%m-%d").to_string();
    let head = git(root, &["rev-parse", "HEAD"]).map(|s| s.trim().to_string());
    let last = meta(&c, "commit");
    let dirty_before: Vec<String> = meta(&c, "dirty").and_then(|d| serde_json::from_str(&d).ok()).unwrap_or_default();
    // What changed, by git when it can say: since the commit indexed last,
    // plus what is uncommitted now or was then.
    let status = head.as_ref().and_then(|_| git(root, &["status", "--porcelain", "-z", "-uall", "--no-renames"]));
    let dirty_now: Vec<String> = status
        .as_deref()
        .map(|s| s.split('\0').filter(|e| e.len() > 3).map(|e| e[3..].to_string()).collect())
        .unwrap_or_default();
    let by_git: Option<HashSet<String>> = match (&head, &last, &status) {
        (Some(h), Some(l), Some(_)) if !stored.is_empty() && meta(&c, "full_day").as_deref() == Some(today.as_str()) => {
            let diff = if h == l { Some(String::new()) } else { git(root, &["diff", "--name-only", "-z", "--no-renames", l, h]) };
            diff.map(|d| d.split('\0').filter(|p| !p.is_empty()).map(str::to_string).chain(dirty_now.iter().cloned()).chain(dirty_before.iter().cloned()).collect())
        }
        _ => None,
    };
    let full = by_git.is_none();
    // The files to look at, with their size and time now (None: gone).
    let mut look: Vec<(String, Option<Seen>)> = Vec::new();
    let mut truncated = false;
    match &by_git {
        Some(paths) => {
            // Files git ignores now (a new .gitignore line) are dropped too.
            let ignored = ignored_by_git(root, paths);
            for rel in paths {
                let md = std::fs::metadata(root.join(rel)).ok().filter(|m| m.is_file());
                let keep = md.as_ref().is_some_and(|m| !skipped(rel) && !ignored.contains(rel) && crate::rag::wanted(&root.join(rel), m.len()));
                look.push((rel.clone(), keep.then(|| md.map(|m| Seen { size: m.len(), mtime: mtime_of(&m) })).flatten()));
            }
        }
        None => {
            let mut seen = HashSet::new();
            for e in crate::rag::walker(root).flatten() {
                let Ok(md) = e.metadata() else { continue };
                if !md.is_file() || !crate::rag::wanted(e.path(), md.len()) {
                    continue;
                }
                let rel = e.path().strip_prefix(root).unwrap_or(e.path()).to_string_lossy().replace('\\', "/");
                if skipped(&rel) {
                    continue;
                }
                if seen.len() >= crate::rag::MAX_FILES {
                    truncated = true;
                    break;
                }
                seen.insert(rel.clone());
                look.push((rel, Some(Seen { size: md.len(), mtime: mtime_of(&md) })));
            }
            for rel in stored.keys().filter(|k| !seen.contains(*k)) {
                look.push((rel.clone(), None));
            }
        }
    }
    // Gone, unchanged, or to read.
    let mut gone = Vec::new();
    let mut to_read = Vec::new();
    let room = crate::rag::MAX_FILES.saturating_sub(stored.len());
    let mut new_files = 0;
    for (rel, now) in look {
        match (now, stored.get(&rel)) {
            (None, Some(_)) => gone.push(rel),
            (None, None) => {}
            (Some(s), Some(old)) if old.size == s.size && old.mtime == s.mtime => {}
            (Some(s), old) => {
                if old.is_none() {
                    new_files += 1;
                    if new_files > room {
                        truncated = true;
                        continue;
                    }
                }
                to_read.push((rel, s));
            }
        }
    }
    let (read, binary): (Vec<Read>, Vec<Read>) = read_all(root, to_read, &stored).into_iter().partition(|f| !f.binary);
    gone.extend(binary.into_iter().filter(|f| stored.contains_key(&f.rel)).map(|f| f.rel));
    let tx = c.transaction()?;
    for rel in &gone {
        for t in ["files WHERE path", "symbols WHERE file", "refs WHERE file", "imports WHERE file"] {
            tx.execute(&format!("DELETE FROM {t} = ?1"), [rel])?;
        }
    }
    let mut parsed = 0;
    let mut added = 0;
    for f in &read {
        let same = stored.get(&f.rel).is_some_and(|s| s.hash == f.hash);
        if !stored.contains_key(&f.rel) {
            added += 1;
        }
        let doc = f.parsed.as_ref().map(|p| p.doc.clone()).unwrap_or_else(|| f.script_doc.clone());
        if same {
            // Touched, not changed: remember the new time only.
            tx.execute("UPDATE files SET size = ?2, mtime = ?3 WHERE path = ?1", params![f.rel, f.size as i64, f.mtime])?;
            continue;
        }
        parsed += 1;
        tx.execute(
            "INSERT OR REPLACE INTO files (path, hash, size, mtime, lang, lines, doc) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![f.rel, f.hash, f.size as i64, f.mtime, f.lang, f.lines as i64, doc],
        )?;
        for t in ["symbols", "refs", "imports"] {
            tx.execute(&format!("DELETE FROM {t} WHERE file = ?1"), [&f.rel])?;
        }
        let Some(p) = &f.parsed else { continue };
        {
            let mut ins = tx.prepare_cached(
                "INSERT INTO symbols (file, name, lname, kind, start, end, sig, doc, parent) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            )?;
            for s in &p.symbols {
                ins.execute(params![f.rel, s.name, s.name.to_lowercase(), s.kind, s.start, s.end, s.sig, s.doc, s.parent])?;
            }
            let mut ins = tx.prepare_cached("INSERT INTO refs (file, name, line) VALUES (?1, ?2, ?3)")?;
            for r in &p.refs {
                ins.execute(params![f.rel, r.name, r.line])?;
            }
            let mut ins = tx.prepare_cached("INSERT INTO imports (file, module, line, child, target) VALUES (?1, ?2, ?3, ?4, NULL)")?;
            for i in &p.imports {
                ins.execute(params![f.rel, i.module, i.line, i.child_mod])?;
            }
        }
    }
    // Imports point at files: all again when files came or went, else
    // only the changed files' own.
    let changed: Vec<&str> = read.iter().filter(|f| f.parsed.is_some()).map(|f| f.rel.as_str()).collect();
    if added + gone.len() > 0 || stored.is_empty() {
        resolve_imports(&tx, root, None)?;
    } else if !changed.is_empty() {
        resolve_imports(&tx, root, Some(&changed))?;
    }
    let anything = parsed + gone.len() > 0;
    if meta(&tx, "built_at").is_none() {
        set_meta(&tx, "built_at", &chrono::Utc::now().to_rfc3339())?;
    }
    set_meta(&tx, "schema", SCHEMA)?;
    set_meta(&tx, "root", &root.display().to_string())?;
    set_meta(&tx, "truncated", if truncated { "1" } else { "0" })?;
    if let Some(h) = &head {
        set_meta(&tx, "commit", h)?;
    }
    set_meta(&tx, "dirty", &serde_json::to_string(&dirty_now)?)?;
    if full {
        set_meta(&tx, "full_day", &today)?;
    }
    // Hot spots: once a day (the 90 days move on), or after a first build.
    if meta(&tx, "hot_day").as_deref() != Some(today.as_str()) || stored.is_empty() {
        let hot = facts::hot_spots(root, &tx)?;
        set_meta(&tx, "hot", &serde_json::to_string(&hot)?)?;
        set_meta(&tx, "hot_day", &today)?;
    }
    if anything || meta(&tx, "facts").is_none() {
        let f = facts::gather(root, &tx)?;
        set_meta(&tx, "facts", &serde_json::to_string(&f)?)?;
    }
    // The brief changes only when what it is made of does (prompt caching).
    let brief = answer::brief(&tx)?;
    if meta(&tx, "brief").as_deref() != Some(brief.as_str()) {
        set_meta(&tx, "brief", &brief)?;
        set_meta(&tx, "brief_at", &chrono::Utc::now().to_rfc3339())?;
    }
    tx.commit()?;
    let files: i64 = c.query_row("SELECT COUNT(*) FROM files", [], |r| r.get(0))?;
    let symbols: i64 = c.query_row("SELECT COUNT(*) FROM symbols", [], |r| r.get(0))?;
    Ok(Report {
        root: root.display().to_string(),
        full,
        files: files as usize,
        parsed,
        removed: gone.len(),
        symbols: symbols as usize,
        ms: started.elapsed().as_millis(),
        truncated,
    })
}

/// Reads and parses files, on a few threads. Unchanged content (same hash)
/// is not parsed.
fn read_all(root: &Path, list: Vec<(String, Seen)>, stored: &HashMap<String, Stored>) -> Vec<Read> {
    let next = std::sync::atomic::AtomicUsize::new(0);
    let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2).clamp(1, 8);
    let out = Mutex::new(Vec::with_capacity(list.len()));
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| {
                loop {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some((rel, seen)) = list.get(i) else { break };
                    let Ok(bytes) = std::fs::read(root.join(rel)) else { continue };
                    let hash = hex(&Sha256::digest(&bytes)[..16]);
                    let text = (!bytes.contains(&0)).then(|| String::from_utf8(bytes).ok()).flatten();
                    let lines = text.as_deref().map(|t| t.lines().count()).unwrap_or(0);
                    let same = stored.get(rel).is_some_and(|s| s.hash == hash);
                    let lang = lang::Lang::of(rel);
                    let parsed = match (&text, same) {
                        (Some(t), false) => lang::parse(rel, t),
                        _ => None,
                    };
                    let r = Read {
                        rel: rel.clone(),
                        hash,
                        size: seen.size,
                        mtime: seen.mtime,
                        lines,
                        parsed,
                        lang: lang.map(|l| l.name()).unwrap_or(""),
                        binary: text.is_none(),
                        script_doc: text.as_deref().filter(|_| lang.is_none()).map(|t| lang::script_doc(rel, t)).unwrap_or_default(),
                    };
                    out.lock().unwrap().push(r);
                }
            });
        }
    });
    let mut v = out.into_inner().unwrap();
    v.sort_by(|a, b| a.rel.cmp(&b.rel));
    v
}

/// Where imports lead, for who_uses: each import's file in the repository
/// (None: another package, the standard library, or not found).
fn resolve_imports(c: &Connection, root: &Path, only: Option<&[&str]>) -> rusqlite::Result<()> {
    let files: Vec<String> = c.prepare("SELECT path FROM files")?.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
    let ctx = Resolver::new(&files, |f| std::fs::read_to_string(root.join(f)).ok());
    let rows: Vec<(i64, String, String, bool)> = {
        let mut q = c.prepare("SELECT rowid, file, module, child FROM imports")?;
        q.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?.collect::<rusqlite::Result<_>>()?
    };
    let only: Option<HashSet<&str>> = only.map(|o| o.iter().copied().collect());
    let mut upd = c.prepare("UPDATE imports SET target = ?2 WHERE rowid = ?1")?;
    for (id, file, module, child) in rows {
        if only.as_ref().is_some_and(|o| !o.contains(file.as_str())) {
            continue;
        }
        upd.execute(params![id, ctx.resolve(&file, &module, child)])?;
    }
    Ok(())
}

/// Turns import text into a file (or, for Go and Java packages, a folder
/// ending in `/`) of the repository. Best effort, by each language's rules.
pub struct Resolver {
    files: HashSet<String>,
    by_name: HashMap<String, Vec<String>>,
    /// Rust crates: name → its `src` folder.
    crates: HashMap<String, String>,
    /// Rust crate roots (`src` folders holding lib.rs or main.rs), longest first.
    crate_dirs: Vec<String>,
    /// Go modules: (folder of go.mod, module path).
    go: Vec<(String, String)>,
}

fn dir_of(p: &str) -> &str {
    p.rsplit_once('/').map(|(d, _)| d).unwrap_or("")
}

fn join(dir: &str, rest: &str) -> String {
    if dir.is_empty() { rest.to_string() } else { format!("{dir}/{rest}") }
}

/// `a/./b/../c` → `a/c`; None if it climbs out of the repository.
fn normalize(p: &str) -> Option<String> {
    let mut out: Vec<&str> = Vec::new();
    for part in p.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                out.pop()?;
            }
            x => out.push(x),
        }
    }
    Some(out.join("/"))
}

impl Resolver {
    /// `read` gives a repository file's text (for Cargo.toml and go.mod).
    pub fn new(files: &[String], read: impl Fn(&str) -> Option<String>) -> Resolver {
        let set: HashSet<String> = files.iter().cloned().collect();
        let mut by_name: HashMap<String, Vec<String>> = HashMap::new();
        for f in files {
            by_name.entry(f.rsplit('/').next().unwrap_or(f).to_string()).or_default().push(f.clone());
        }
        let mut crates = HashMap::new();
        let mut crate_dirs = Vec::new();
        let mut go = Vec::new();
        for f in files {
            let (dir, name) = (dir_of(f), f.rsplit('/').next().unwrap_or(f));
            if name == "Cargo.toml" {
                let src = join(dir, "src");
                if set.contains(&join(&src, "lib.rs")) || set.contains(&join(&src, "main.rs")) {
                    crate_dirs.push(src.clone());
                    if let Some(n) = read(f).and_then(|t| facts::toml_value(&t, "package", "name")) {
                        crates.insert(n.replace('-', "_"), src);
                    }
                }
            }
            if name == "go.mod"
                && let Some(m) = read(f).and_then(|t| t.lines().find_map(|l| l.strip_prefix("module ").map(|m| m.trim().to_string())))
            {
                go.push((dir.to_string(), m));
            }
        }
        crate_dirs.sort_by_key(|d| std::cmp::Reverse(d.len()));
        Resolver { files: set, by_name, crates, crate_dirs, go }
    }

    fn first(&self, cands: impl IntoIterator<Item = String>) -> Option<String> {
        cands.into_iter().find(|c| self.files.contains(c))
    }

    /// A file whose path ends with `tail` (the shortest such path).
    fn ending(&self, tail: &str) -> Option<String> {
        let name = tail.rsplit('/').next()?;
        self.by_name
            .get(name)?
            .iter()
            .filter(|f| *f == tail || f.ends_with(&format!("/{tail}")))
            .min_by_key(|f| f.len())
            .cloned()
    }

    pub fn resolve(&self, file: &str, module: &str, child: bool) -> Option<String> {
        let to = match lang::Lang::of(file)? {
            lang::Lang::Rust => self.rust(file, module, child),
            lang::Lang::TypeScript | lang::Lang::Tsx | lang::Lang::JavaScript | lang::Lang::Svelte => self.js(file, module),
            lang::Lang::Python => self.python(file, module),
            lang::Lang::Go => self.go(module),
            lang::Lang::Java => self.java(module),
        };
        to.filter(|t| t != file)
    }

    /// The folder a Rust file's child modules live in.
    fn rust_mod_dir(file: &str) -> String {
        let name = file.rsplit('/').next().unwrap_or(file);
        if matches!(name, "mod.rs" | "lib.rs" | "main.rs") {
            dir_of(file).to_string()
        } else {
            file.trim_end_matches(".rs").to_string()
        }
    }

    /// The longest path of modules that is a file: crate::a::b::Item → a/b.rs;
    /// none: the item is in `base`'s own module file.
    fn rust_module(&self, base: &str, segs: &[&str]) -> Option<String> {
        (1..=segs.len())
            .rev()
            .find_map(|n| {
                let p = join(base, &segs[..n].join("/"));
                self.first([format!("{p}.rs"), format!("{p}/mod.rs")])
            })
            .or_else(|| self.first([format!("{base}.rs"), join(base, "mod.rs"), join(base, "lib.rs"), join(base, "main.rs")]))
    }

    fn rust(&self, file: &str, module: &str, child: bool) -> Option<String> {
        let here = Self::rust_mod_dir(file);
        if child {
            return self.first([format!("{}.rs", join(&here, module)), join(&here, &format!("{module}/mod.rs"))]);
        }
        let module = module.trim_start_matches("::");
        let segs: Vec<&str> = module.split("::").take_while(|s| !s.starts_with('{') && *s != "*").collect();
        let (first, rest) = segs.split_first()?;
        match *first {
            "crate" => {
                let base = self.crate_dirs.iter().find(|d| file.starts_with(&format!("{d}/")))?;
                self.rust_module(base, rest)
            }
            "self" => self.rust_module(&here, rest),
            "super" => {
                let mut dir = dir_of(&here).to_string();
                let mut rest = rest;
                while rest.first() == Some(&"super") {
                    dir = dir_of(&dir).to_string();
                    rest = &rest[1..];
                }
                if rest.is_empty() {
                    return self.first([format!("{dir}.rs"), join(&dir, "mod.rs")]);
                }
                self.rust_module(&dir, rest)
            }
            name => match self.crates.get(name) {
                // Another crate of this workspace.
                Some(src) => self.rust_module(src, rest).or_else(|| self.first([join(src, "lib.rs")])),
                // A module of the file's own (2018 paths), else outside.
                None => (1..=segs.len()).rev().find_map(|n| {
                    let p = join(&here, &segs[..n].join("/"));
                    self.first([format!("{p}.rs"), format!("{p}/mod.rs")])
                }),
            },
        }
    }

    fn js(&self, file: &str, module: &str) -> Option<String> {
        let dir = dir_of(file);
        let bases: Vec<String> = if module.starts_with('.') {
            vec![normalize(&join(dir, module))?]
        } else {
            // SvelteKit's $lib and the common @ alias: under an ancestor's src/;
            // anything else is a package.
            let rest = module.strip_prefix("$lib/").or_else(|| module.strip_prefix("@/"))?;
            let sub = if module.starts_with("$lib/") { "src/lib" } else { "src" };
            let mut out = Vec::new();
            let mut d = dir;
            loop {
                out.push(join(&join(d, sub), rest));
                if d.is_empty() {
                    break;
                }
                d = dir_of(d);
            }
            out
        };
        for b in bases {
            let stem = b.strip_suffix(".js").unwrap_or(&b);
            let cands = [
                b.clone(),
                format!("{b}.ts"),
                format!("{b}.tsx"),
                format!("{b}.js"),
                format!("{b}.jsx"),
                format!("{b}.mjs"),
                format!("{b}.svelte"),
                format!("{b}.svelte.ts"),
                format!("{stem}.ts"),
                format!("{b}/index.ts"),
                format!("{b}/index.tsx"),
                format!("{b}/index.js"),
            ];
            if let Some(f) = self.first(cands) {
                return Some(f);
            }
        }
        None
    }

    fn python(&self, file: &str, module: &str) -> Option<String> {
        let dots = module.chars().take_while(|c| *c == '.').count();
        let rest = module[dots..].replace('.', "/");
        if dots > 0 {
            let mut dir = dir_of(file).to_string();
            for _ in 1..dots {
                dir = dir_of(&dir).to_string();
            }
            let p = join(&dir, &rest);
            return if rest.is_empty() {
                self.first([join(&dir, "__init__.py")])
            } else {
                self.first([format!("{p}.py"), join(&p, "__init__.py")])
            };
        }
        // `from a.b import c`: a/b.py or a/b/__init__.py anywhere (src layouts).
        let mut parts: Vec<&str> = rest.split('/').collect();
        while !parts.is_empty() {
            let p = parts.join("/");
            if let Some(f) = self.ending(&format!("{p}.py")).or_else(|| self.ending(&format!("{p}/__init__.py"))) {
                return Some(f);
            }
            parts.pop();
        }
        None
    }

    fn go(&self, module: &str) -> Option<String> {
        self.go.iter().find_map(|(dir, m)| {
            let rest = if module == m { "" } else { module.strip_prefix(&format!("{m}/"))? };
            let d = join(dir, rest);
            let prefix = if d.is_empty() { String::new() } else { format!("{d}/") };
            // The package's folder, if it holds Go files.
            self.files
                .iter()
                .any(|f| f.starts_with(&prefix) && f.ends_with(".go") && !f[prefix.len()..].contains('/'))
                .then_some(prefix)
        })
    }

    fn java(&self, module: &str) -> Option<String> {
        let mut parts: Vec<&str> = module.split('.').collect();
        if parts.last() == Some(&"*") {
            parts.pop();
            let p = format!("{}/", parts.join("/"));
            return self
                .files
                .iter()
                .filter(|f| f.contains(&p) && f.ends_with(".java"))
                .map(|f| format!("{}/", dir_of(f)))
                .min_by_key(|d| d.len());
        }
        // A class, or a static member of one (drop the last part).
        while parts.len() > 1 {
            if let Some(f) = self.ending(&format!("{}.java", parts.join("/"))) {
                return Some(f);
            }
            parts.pop();
        }
        None
    }
}

/// Brings the map up to date if it was not checked lately. A build already
/// running elsewhere: waits for it when there is no map yet, else answers
/// from what there is.
pub fn fresh(data: &Path, root: &Path) -> anyhow::Result<()> {
    let recent = CHECKED.lock().unwrap().get_or_insert_default().get(root).is_some_and(|t| t.elapsed() < FRESH);
    let exists = db_path(data, root).exists();
    if recent && exists {
        return Ok(());
    }
    let r = update(data, root)?;
    if r.files == 0 && !exists {
        // Someone else is building it: wait (up to a minute).
        for _ in 0..600 {
            if !BUILDING.lock().unwrap().get_or_insert_default().contains(root) {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    Ok(())
}

/// Brings the map up to date in the background, if it was not lately.
pub fn refresh_soon(data: &Path, root: &Path) {
    let recent = CHECKED.lock().unwrap().get_or_insert_default().get(root).is_some_and(|t| t.elapsed() < FRESH);
    let busy = BUILDING.lock().unwrap().get_or_insert_default().contains(root);
    if recent || busy {
        return;
    }
    let (data, root) = (data.to_path_buf(), root.to_path_buf());
    std::thread::spawn(move || {
        if let Err(e) = update(&data, &root) {
            tracing::warn!("map of {}: {e:#}", root.display());
        }
    });
}

/// The brief for a chat in `cwd`, as built last (cheap: one read). Starts
/// a build or an update in the background, so the next chat has it.
pub fn brief_for(data: &Path, cwd: &str) -> Option<String> {
    let root = root_of(Path::new(cwd))?;
    let path = db_path(data, &root);
    refresh_soon(data, &root);
    if !path.exists() {
        return None;
    }
    let c = Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).ok()?;
    c.busy_timeout(Duration::from_secs(2)).ok()?;
    meta(&c, "brief").filter(|b| !b.trim().is_empty())
}

/// The tools awak's MCP server offers from the map.
pub const TOOLS: [&str; 4] = ["project_map", "find_symbol", "outline", "who_uses"];

/// Their definitions, for the MCP server's tool list.
pub fn tool_defs() -> Vec<Value> {
    let folder = json!({"type": "string", "description": "Another repository folder (default: this workspace's)"});
    vec![
        json!({"name": "project_map",
            "description": "The repository at a glance, from awak's project map (built without AI): languages, build/test/lint \
commands, the folders with what each is for, and files changed most lately. With `path` (a folder), that folder's \
subfolders and files with their one-line descriptions. Start here in a project you do not know.",
            "inputSchema": {"type": "object", "properties": {
                "path": {"type": "string", "description": "A folder of the repository to look into (default: the whole repository)"},
                "folder": folder}}}),
        json!({"name": "find_symbol",
            "description": "Where a function, type, method, class or constant is defined: file:line range, signature and doc \
comment. Case-insensitive, ranked (exact names first, then prefixes, parts and near spellings); `Type::method` or \
`Type.method` narrows to a type's member. Read only the returned line range afterwards.",
            "inputSchema": {"type": "object", "properties": {
                "name": {"type": "string", "description": "The name, or part of it"},
                "kind": {"type": "string", "description": "Only this kind: fn, method, struct, enum, trait, type, class, interface, const, module, macro, component"},
                "limit": {"type": "integer", "description": "How many (default 8, at most 25)"},
                "folder": folder}, "required": ["name"]}}),
        json!({"name": "outline",
            "description": "A file's symbols (functions, types, methods, constants) with their line ranges and signatures, and \
what it imports, without reading the file. Then read only the lines you need.",
            "inputSchema": {"type": "object", "properties": {
                "file": {"type": "string", "description": "The file: its path in the repository, an absolute path, or a unique file name"},
                "folder": folder}, "required": ["file"]}}),
        json!({"name": "who_uses",
            "description": "Who uses a symbol or a file: for a file, the files importing it; for a name, its call sites and \
references (matched by name, so best effort) and the files importing it, as file:line. Capped; ask for a narrower name \
if there are many.",
            "inputSchema": {"type": "object", "properties": {
                "target": {"type": "string", "description": "A symbol name, or a file path"},
                "folder": folder}, "required": ["target"]}}),
    ]
}

/// Answers one of the map's tools for a workspace folder (built or brought
/// up to date first). Blocks.
pub fn call(data: &Path, cwd: &str, tool: &str, args: &Value) -> anyhow::Result<String> {
    let s = |k: &str| args[k].as_str().map(str::trim).filter(|v| !v.is_empty());
    // An absolute path picks its own repository.
    let dir = s("folder").map(PathBuf::from).or_else(|| {
        ["file", "target", "path"].iter().find_map(|k| s(k).filter(|p| p.starts_with('/')).map(PathBuf::from)).and_then(|p| {
            let d = if p.is_dir() { p } else { p.parent()?.to_path_buf() };
            d.is_dir().then_some(d)
        })
    });
    let dir = dir.unwrap_or_else(|| PathBuf::from(cwd));
    let root = root_of(&dir).ok_or_else(|| anyhow!("no project folder to map ({}): open the chat in a repository folder", dir.display()))?;
    fresh(data, &root)?;
    let c = open(&db_path(data, &root)).context("opening the project map")?;
    let rel = |p: &str| -> String {
        let p = p.trim();
        let canon = std::fs::canonicalize(p).ok();
        canon
            .as_deref()
            .and_then(|c| c.strip_prefix(&root).ok())
            .or_else(|| Path::new(p).strip_prefix(&root).ok())
            .map(|r| r.to_string_lossy().into_owned())
            .unwrap_or_else(|| p.trim_start_matches("./").trim_end_matches('/').to_string())
    };
    Ok(match tool {
        "project_map" => answer::project_map(&c, &root, s("path").map(rel).as_deref())?,
        "find_symbol" => answer::find_symbol(&c, s("name").ok_or_else(|| anyhow!("say which name"))?, s("kind"), args["limit"].as_u64().unwrap_or(8) as usize)?,
        "outline" => answer::outline(&c, &rel(s("file").ok_or_else(|| anyhow!("say which file"))?))?,
        "who_uses" => answer::who_uses(&c, &root, &rel(s("target").ok_or_else(|| anyhow!("say which symbol or file"))?))?,
        other => anyhow::bail!("no map tool {other}"),
    })
}

/// The map's numbers, for `awak map stats` and the benchmarks.
pub fn stats(data: &Path, root: &Path) -> anyhow::Result<Value> {
    let path = db_path(data, root);
    let c = open(&path)?;
    let n = |t: &str| c.query_row(&format!("SELECT COUNT(*) FROM {t}"), [], |r| r.get::<_, i64>(0)).unwrap_or(0);
    let kinds: Vec<(String, i64)> = c
        .prepare("SELECT kind, COUNT(*) FROM symbols GROUP BY kind ORDER BY 2 DESC")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let resolved: i64 = c.query_row("SELECT COUNT(*) FROM imports WHERE target IS NOT NULL", [], |r| r.get(0))?;
    let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0) + std::fs::metadata(path.with_extension("db-wal")).map(|m| m.len()).unwrap_or(0);
    Ok(json!({
        "root": root.display().to_string(),
        "db": path.display().to_string(),
        "db_bytes": size,
        "files": n("files"),
        "parsed_files": c.query_row("SELECT COUNT(*) FROM files WHERE lang != ''", [], |r| r.get::<_, i64>(0)).unwrap_or(0),
        "symbols": n("symbols"),
        "kinds": kinds.into_iter().map(|(k, v)| json!([k, v])).collect::<Vec<_>>(),
        "refs": n("refs"),
        "imports": n("imports"),
        "imports_resolved": resolved,
        "built_at": meta(&c, "built_at"),
        "brief_bytes": meta(&c, "brief").map(|b| b.len()).unwrap_or(0),
    }))
}

/// Every map awak keeps: (repository root, when it was first built).
pub fn all(data: &Path) -> Vec<(String, String)> {
    let Ok(dir) = std::fs::read_dir(data.join("maps")) else { return vec![] };
    let mut out: Vec<(String, String)> = dir
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "db"))
        .filter_map(|e| {
            let c = Connection::open_with_flags(e.path(), rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).ok()?;
            Some((meta(&c, "root")?, meta(&c, "built_at")?))
        })
        .collect();
    out.sort();
    out
}

#[cfg(test)]
mod tests;
