//! Retrieval for agents: a keyword (BM25) index over a workspace's folder,
//! the user's knowledge folders and crew memory. Agents reach it through the
//! `search` tool of awak's MCP server (`awak mcp`), so they can find the few
//! relevant chunks instead of grepping and reading whole files.
//!
//! No embedding model: it has to run on small servers. Code and notes are
//! full of exact identifiers, which keyword search handles well; identifiers
//! are also split (`parseDate`, `parse_date` → parse, date).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use chrono::{DateTime, Utc};
use serde::Serialize;

const CHUNK_LINES: usize = 50;
const CHUNK_STEP: usize = 40;
pub const MAX_FILE_BYTES: u64 = 256 * 1024;
pub const MAX_FILES: usize = 20_000;
const MAX_CHUNKS: usize = 80_000;
/// How long an index is trusted before checking the folder for changes.
const FRESH: Duration = Duration::from_secs(30);
const K1: f32 = 1.2;
const B: f32 = 0.75;

#[derive(Default)]
pub struct Rag {
    indexes: Mutex<HashMap<PathBuf, Arc<Index>>>,
    /// One build per folder at a time.
    building: Mutex<HashSet<PathBuf>>,
}

struct Chunk {
    file: u32,
    start: u32,
    end: u32,
    len: u32,
}

struct Index {
    root: PathBuf,
    files: Vec<String>,
    chunks: Vec<Chunk>,
    terms: HashMap<String, u32>,
    postings: Vec<Vec<(u32, u16)>>,
    avg_len: f32,
    signature: (usize, u64, SystemTime),
    checked: Mutex<Instant>,
    built_at: DateTime<Utc>,
    truncated: bool,
}

#[derive(Serialize, Clone, Debug)]
pub struct Hit {
    pub path: String,
    pub start: u32,
    pub end: u32,
    pub score: f32,
    pub text: String,
}

#[derive(Serialize, Clone, Debug)]
pub struct Status {
    pub root: String,
    pub files: usize,
    pub chunks: usize,
    pub terms: usize,
    pub built_at: DateTime<Utc>,
    pub truncated: bool,
}

const STOP: &[&str] = &[
    "the", "and", "for", "with", "that", "this", "from", "are", "was", "but", "not", "you", "have", "has", "had", "its",
    "into", "than", "then", "there", "their", "they", "them", "our", "out", "all", "any", "can", "will", "would",
    "should", "could", "what", "when", "where", "which", "who", "how", "why", "use", "used", "using", "let", "var",
    "pub", "fn", "self", "mut", "return", "if", "else", "in", "of", "to", "is", "it", "on", "or", "an", "as", "at",
    "be", "by", "do", "we", "a", "i",
];

/// Lowercase words, with identifiers also split into their parts.
pub fn tokens(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for word in text.split(|c: char| !c.is_alphanumeric() && c != '_') {
        if word.is_empty() || word.len() > 64 {
            continue;
        }
        let lower = word.to_lowercase();
        let mut parts: Vec<String> = Vec::new();
        for piece in word.split('_').filter(|p| !p.is_empty()) {
            // camelCase and PascalCase boundaries.
            let mut cur = String::new();
            let chars: Vec<char> = piece.chars().collect();
            for (i, ch) in chars.iter().enumerate() {
                let boundary = i > 0
                    && ch.is_uppercase()
                    && (chars[i - 1].is_lowercase() || chars.get(i + 1).is_some_and(|n| n.is_lowercase()));
                if boundary && !cur.is_empty() {
                    parts.push(std::mem::take(&mut cur).to_lowercase());
                }
                cur.push(*ch);
            }
            if !cur.is_empty() {
                parts.push(cur.to_lowercase());
            }
        }
        let keep = |t: &str| t.chars().count() >= 2 && !STOP.contains(&t);
        if keep(&lower) {
            out.push(lower.clone());
        }
        if parts.len() > 1 {
            for p in parts {
                if p != lower && keep(&p) {
                    out.push(p);
                }
            }
        }
    }
    out
}

/// Folders right in the home folder that hold no code and that macOS
/// guards: reading them makes it ask the user to let awak at their photos,
/// documents and so on.
const PRIVATE: &[&str] = &["Library", "Pictures", "Movies", "Music", "Desktop", "Documents", "Downloads", "Applications", "Public", "Sites"];

pub fn walker(root: &Path) -> ignore::Walk {
    walker_in(root, std::env::var_os("HOME").map(std::path::PathBuf::from))
}

fn walker_in(root: &Path, home: Option<std::path::PathBuf>) -> ignore::Walk {
    ignore::WalkBuilder::new(root)
        .hidden(true)
        .git_ignore(true)
        .git_global(false)
        .require_git(false)
        .follow_links(false)
        .filter_entry(move |e| {
            let n = e.file_name().to_string_lossy();
            let private = home.as_deref().is_some_and(|h| e.path().parent() == Some(h) && PRIVATE.contains(&n.as_ref()))
                || n.ends_with(".photoslibrary")
                || n.ends_with(".photolibrary");
            !private && !skip_dir(&n)
        })
        .build()
}

/// Folders of dependencies and build output, never indexed.
pub fn skip_dir(name: &str) -> bool {
    matches!(name, "node_modules" | "target" | "dist" | "build" | ".git" | "vendor" | "__pycache__" | ".venv")
}

pub fn wanted(path: &Path, size: u64) -> bool {
    if size == 0 || size > MAX_FILE_BYTES {
        return false;
    }
    let name = path.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    if name.ends_with(".lock") || name.ends_with("-lock.json") || name.ends_with(".min.js") || name.ends_with(".map") {
        return false;
    }
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    !matches!(
        ext.as_str(),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "ico" | "icns" | "pdf" | "zip" | "gz" | "tar" | "xz" | "7z" | "woff"
            | "woff2" | "ttf" | "otf" | "mp3" | "mp4" | "mov" | "wav" | "so" | "dylib" | "a" | "o" | "rlib" | "exe"
            | "bin" | "db" | "sqlite" | "wasm" | "rgba" | "class" | "jar" | "apk" | "pyc"
    )
}

/// What the folder looks like now: file count, total size, newest change.
fn signature(root: &Path) -> (usize, u64, SystemTime) {
    let mut n = 0;
    let mut size = 0;
    let mut newest = SystemTime::UNIX_EPOCH;
    for e in walker(root).flatten() {
        let Ok(md) = e.metadata() else { continue };
        if !md.is_file() || !wanted(e.path(), md.len()) {
            continue;
        }
        n += 1;
        size += md.len();
        if let Ok(m) = md.modified() {
            newest = newest.max(m);
        }
        if n >= MAX_FILES {
            break;
        }
    }
    (n, size, newest)
}

fn build(root: &Path) -> Index {
    let sig = signature(root);
    let mut files = Vec::new();
    let mut chunks = Vec::new();
    let mut terms: HashMap<String, u32> = HashMap::new();
    let mut postings: Vec<Vec<(u32, u16)>> = Vec::new();
    let mut total_len: u64 = 0;
    let mut truncated = false;
    'files: for e in walker(root).flatten() {
        let Ok(md) = e.metadata() else { continue };
        if !md.is_file() || !wanted(e.path(), md.len()) {
            continue;
        }
        let Ok(bytes) = std::fs::read(e.path()) else { continue };
        // Binary files have NUL bytes; skip them and anything not UTF-8.
        if bytes.contains(&0) {
            continue;
        }
        let Ok(text) = String::from_utf8(bytes) else { continue };
        if files.len() >= MAX_FILES {
            truncated = true;
            break;
        }
        let rel = e.path().strip_prefix(root).unwrap_or(e.path()).display().to_string();
        let file_id = files.len() as u32;
        // The path is searchable too (as part of every chunk of the file).
        let path_tokens = tokens(&rel);
        files.push(rel);
        let lines: Vec<&str> = text.lines().collect();
        let mut start = 0;
        loop {
            if chunks.len() >= MAX_CHUNKS {
                truncated = true;
                break 'files;
            }
            let end = (start + CHUNK_LINES).min(lines.len());
            let mut tf: HashMap<u32, u16> = HashMap::new();
            let mut len = 0u32;
            for t in lines[start..end].iter().flat_map(|l| tokens(l)).chain(path_tokens.iter().cloned()) {
                let next = terms.len() as u32;
                let id = *terms.entry(t).or_insert(next);
                if id as usize == postings.len() {
                    postings.push(Vec::new());
                }
                *tf.entry(id).or_insert(0) += 1;
                len += 1;
            }
            let chunk_id = chunks.len() as u32;
            for (id, n) in tf {
                postings[id as usize].push((chunk_id, n));
            }
            total_len += len as u64;
            chunks.push(Chunk { file: file_id, start: start as u32 + 1, end: end as u32, len });
            if end >= lines.len() {
                break;
            }
            start += CHUNK_STEP;
        }
    }
    let avg_len = if chunks.is_empty() { 1.0 } else { total_len as f32 / chunks.len() as f32 };
    Index {
        root: root.to_path_buf(),
        files,
        chunks,
        terms,
        postings,
        avg_len,
        signature: sig,
        checked: Mutex::new(Instant::now()),
        built_at: Utc::now(),
        truncated,
    }
}

impl Index {
    fn search(&self, query: &[String], k: usize) -> Vec<(f32, u32)> {
        let n = self.chunks.len() as f32;
        let mut scores: HashMap<u32, f32> = HashMap::new();
        let unique: HashSet<&String> = query.iter().collect();
        for t in unique {
            let Some(&id) = self.terms.get(t) else { continue };
            let list = &self.postings[id as usize];
            let df = list.len() as f32;
            let idf = ((n - df + 0.5) / (df + 0.5) + 1.0).ln();
            for &(c, tf) in list {
                let len = self.chunks[c as usize].len as f32;
                let tf = tf as f32;
                let s = idf * tf * (K1 + 1.0) / (tf + K1 * (1.0 - B + B * len / self.avg_len));
                *scores.entry(c).or_insert(0.0) += s;
            }
        }
        let mut top: Vec<(f32, u32)> = scores.into_iter().map(|(c, s)| (s, c)).collect();
        top.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
        // Overlapping chunks of one file: keep the best one per region.
        let mut out: Vec<(f32, u32)> = Vec::new();
        for (s, c) in top {
            let ch = &self.chunks[c as usize];
            let overlaps = out.iter().any(|(_, o)| {
                let oc = &self.chunks[*o as usize];
                oc.file == ch.file && oc.start <= ch.end && ch.start <= oc.end
            });
            if !overlaps {
                out.push((s, c));
            }
            if out.len() >= k {
                break;
            }
        }
        out
    }

    fn status(&self) -> Status {
        Status {
            root: self.root.display().to_string(),
            files: self.files.len(),
            chunks: self.chunks.len(),
            terms: self.terms.len(),
            built_at: self.built_at,
            truncated: self.truncated,
        }
    }
}

/// The lines of a chunk, at most `max` characters.
fn excerpt(path: &Path, start: u32, end: u32, max: usize) -> String {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let mut out = String::new();
    for (i, l) in text.lines().enumerate().skip(start as usize - 1).take((end + 1 - start) as usize) {
        let line = format!("{:>5}  {l}\n", i + 1);
        if out.len() + line.len() > max {
            out.push_str("      …\n");
            break;
        }
        out.push_str(&line);
    }
    out
}

impl Rag {
    /// The index for a folder, built or rebuilt if needed.
    fn index(&self, root: &Path) -> Option<Arc<Index>> {
        let root = std::fs::canonicalize(root).ok()?;
        if !root.is_dir() {
            return None;
        }
        if let Some(ix) = self.indexes.lock().unwrap().get(&root).cloned() {
            let stale = {
                let mut checked = ix.checked.lock().unwrap();
                if checked.elapsed() < FRESH {
                    false
                } else {
                    *checked = Instant::now();
                    signature(&root) != ix.signature
                }
            };
            if !stale {
                return Some(ix);
            }
        }
        // Another caller is building it: use the old index meanwhile, if any.
        if !self.building.lock().unwrap().insert(root.clone()) {
            return self.indexes.lock().unwrap().get(&root).cloned();
        }
        let started = Instant::now();
        let ix = Arc::new(build(&root));
        tracing::info!(
            "indexed {} ({} files, {} chunks) in {:.1}s",
            root.display(),
            ix.files.len(),
            ix.chunks.len(),
            started.elapsed().as_secs_f32()
        );
        self.indexes.lock().unwrap().insert(root.clone(), ix.clone());
        self.building.lock().unwrap().remove(&root);
        Some(ix)
    }

    /// Searches the folders and returns the best `k` chunks overall.
    pub fn search(&self, roots: &[PathBuf], query: &str, k: usize) -> Vec<Hit> {
        let q = tokens(query);
        if q.is_empty() {
            return vec![];
        }
        let k = k.clamp(1, 30);
        let mut hits: Vec<(f32, Arc<Index>, u32)> = Vec::new();
        let mut seen = HashSet::new();
        for r in roots {
            let Some(ix) = self.index(r) else { continue };
            if !seen.insert(ix.root.clone()) {
                continue;
            }
            for (s, c) in ix.search(&q, k) {
                hits.push((s, ix.clone(), c));
            }
        }
        hits.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
        hits.truncate(k);
        hits.into_iter()
            .map(|(score, ix, c)| {
                let ch = &ix.chunks[c as usize];
                let path = ix.root.join(&ix.files[ch.file as usize]);
                Hit {
                    text: excerpt(&path, ch.start, ch.end, 2400),
                    path: path.display().to_string(),
                    start: ch.start,
                    end: ch.end,
                    score: (score * 100.0).round() / 100.0,
                }
            })
            .collect()
    }

    /// Indexes the folders now (or refreshes them) and reports on them.
    pub fn refresh(&self, roots: &[PathBuf]) -> Vec<Status> {
        roots.iter().filter_map(|r| self.index(r)).map(|ix| ix.status()).collect()
    }

    pub fn status(&self) -> Vec<Status> {
        self.indexes.lock().unwrap().values().map(|ix| ix.status()).collect()
    }

    /// Forgets a folder's index (it is rebuilt on the next search).
    pub fn forget(&self, root: &Path) {
        if let Ok(root) = std::fs::canonicalize(root) {
            self.indexes.lock().unwrap().remove(&root);
        }
    }
}

/// Formats hits for an agent: path, lines, then the numbered lines.
pub fn format(hits: &[Hit]) -> String {
    if hits.is_empty() {
        return "No matches. Try other words (identifiers, error messages, file names).".into();
    }
    let mut out = String::new();
    for h in hits {
        out.push_str(&format!("{}:{}-{} (score {})\n{}\n", h.path, h.start, h.end, h.score, h.text));
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn stays_out_of_private_folders() {
        let home = crate::test_dir().join(format!("awak-rag-home-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        for d in ["Pictures/Photos Library.photoslibrary", "Documents", "Library/Mail", "code/src", "notes.photoslibrary"] {
            std::fs::create_dir_all(home.join(d)).unwrap();
        }
        for f in ["Pictures/a.txt", "Documents/b.txt", "Library/Mail/c.txt", "code/src/main.rs", "todo.md"] {
            std::fs::write(home.join(f), "x").unwrap();
        }
        let seen: Vec<String> = super::walker_in(&home, Some(home.clone()))
            .flatten()
            .filter(|e| e.path().is_file())
            .map(|e| e.path().strip_prefix(&home).unwrap().display().to_string())
            .collect();
        let mut seen = seen;
        seen.sort();
        assert_eq!(seen, ["code/src/main.rs", "todo.md"], "not Pictures, Documents or Library (macOS would ask the user)");
        // Inside Documents on purpose (the workspace is there): read.
        let docs: Vec<_> = super::walker_in(&home.join("Documents"), Some(home.clone())).flatten().filter(|e| e.path().is_file()).collect();
        assert_eq!(docs.len(), 1);
        let _ = std::fs::remove_dir_all(&home);
    }

    use super::*;

    #[test]
    fn splits_identifiers() {
        let t = tokens("fn parseDate(input) -> HTTPServer { parse_date_v2 }");
        for w in ["parsedate", "parse", "date", "input", "httpserver", "http", "server", "parse_date_v2", "v2"] {
            assert!(t.contains(&w.to_string()), "{w} missing from {t:?}");
        }
        assert!(!t.contains(&"fn".to_string()));
    }

    #[test]
    fn finds_the_right_chunk() {
        let dir = crate::test_dir().join(format!("awak-rag-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::create_dir_all(dir.join("node_modules/x")).unwrap();
        let mut long = String::new();
        for i in 0..200 {
            long.push_str(&format!("let filler_{i} = {i};\n"));
        }
        long.push_str("fn compute_invoice_tax(total: f64) -> f64 { total * TAX_RATE }\n");
        std::fs::write(dir.join("src/billing.rs"), &long).unwrap();
        std::fs::write(dir.join("src/other.rs"), "fn unrelated() {}\n").unwrap();
        std::fs::write(dir.join("node_modules/x/index.js"), "computeInvoiceTax()").unwrap();
        std::fs::write(dir.join("logo.png"), [0u8, 1, 2]).unwrap();
        let rag = Rag::default();
        let hits = rag.search(std::slice::from_ref(&dir), "invoice tax", 5);
        assert!(!hits.is_empty());
        assert!(hits[0].path.ends_with("src/billing.rs"), "{hits:?}");
        assert!(hits[0].start <= 201 && hits[0].end >= 201, "{:?}", hits[0]);
        assert!(hits[0].text.contains("compute_invoice_tax"));
        assert!(hits.iter().all(|h| !h.path.contains("node_modules")));
        // Changes are picked up once the index is no longer trusted as fresh.
        std::fs::write(dir.join("src/new.rs"), "fn refund_shipping_fee() {}\n").unwrap();
        {
            let root = std::fs::canonicalize(&dir).unwrap();
            let ix = rag.indexes.lock().unwrap().get(&root).cloned().unwrap();
            *ix.checked.lock().unwrap() = Instant::now() - FRESH * 2;
        }
        let hits = rag.search(std::slice::from_ref(&dir), "refund shipping", 3);
        assert!(hits.first().is_some_and(|h| h.path.ends_with("src/new.rs")), "{hits:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
