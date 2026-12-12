//! What the map's tools answer, and the brief chats start with. Short on
//! purpose (each answer has a hard cap) and pointing at file:line ranges,
//! so an agent reads only those lines instead of whole files.

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use rusqlite::{Connection, params};

use super::facts::{self, Facts};
use super::lang::clip;
use super::meta;

/// Hard caps, in bytes (about four to a token).
pub const BRIEF_MAX: usize = 6000;
const MAP_MAX: usize = 5000;
const FIND_MAX: usize = 3000;
const OUTLINE_MAX: usize = 5000;
const USES_MAX: usize = 3500;

fn facts_of(c: &Connection) -> Facts {
    meta(c, "facts").and_then(|f| serde_json::from_str(&f).ok()).unwrap_or_default()
}

fn hot_of(c: &Connection) -> Vec<(String, u32)> {
    meta(c, "hot").and_then(|f| serde_json::from_str(&f).ok()).unwrap_or_default()
}

fn root_of(c: &Connection) -> PathBuf {
    meta(c, "root").map(PathBuf::from).unwrap_or_default()
}

/// Cuts `s` to at most `max` bytes at a line end, saying so.
fn capped(mut s: String, max: usize) -> String {
    if s.len() <= max {
        return s;
    }
    let mut cut = max.saturating_sub(40);
    while !s.is_char_boundary(cut) {
        cut -= 1;
    }
    cut = s[..cut].rfind('\n').map(|i| i + 1).unwrap_or(cut);
    s.truncate(cut);
    s.push_str("… (cut to stay short)\n");
    s
}

/// The folders worth naming: two files or more, at most three levels
/// deep, and not just a way through to one subfolder. By path.
fn main_folders(c: &Connection, max: usize) -> rusqlite::Result<Vec<(String, usize)>> {
    let all = facts::folders(c)?;
    let mut keep: Vec<(String, usize)> = Vec::new();
    for (dir, (n, _)) in &all {
        if *n < 2 || dir.matches('/').count() > 2 {
            continue;
        }
        // Most of it in one subfolder, few files of its own: skip it.
        let prefix = format!("{dir}/");
        let biggest_child = all
            .range(prefix.clone()..)
            .take_while(|(k, _)| k.starts_with(&prefix))
            .filter(|(k, _)| !k[prefix.len()..].contains('/'))
            .map(|(_, (m, _))| *m)
            .max()
            .unwrap_or(0);
        if biggest_child * 10 >= n * 9 {
            continue;
        }
        keep.push((dir.clone(), *n));
    }
    if keep.len() > max {
        // The biggest ones, back in path order.
        keep.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        keep.truncate(max);
        keep.sort();
    }
    Ok(keep)
}

fn commands_text(f: &Facts, per_kind: usize) -> String {
    let mut out = String::new();
    let mut kinds: Vec<&str> = Vec::new();
    for c in &f.commands {
        if !kinds.contains(&c.kind.as_str()) {
            kinds.push(&c.kind);
        }
    }
    for k in kinds {
        let list: Vec<String> = f.commands.iter().filter(|c| c.kind == k).take(per_kind).map(|c| format!("`{}` ({})", c.cmd, c.from)).collect();
        let label = if k == "ci" { "CI runs" } else { k };
        let _ = writeln!(out, "- {label}: {}", list.join("; "));
    }
    out
}

/// The brief at the start of every chat in this repository: what it is,
/// its commands, main folders and hot spots. Made from the map alone, so
/// it is the same bytes in every chat until the map changes (Claude's
/// prompt cache then reuses it), and never longer than BRIEF_MAX.
pub fn brief(c: &Connection) -> rusqlite::Result<String> {
    let f = facts_of(c);
    let root = root_of(c);
    let files: i64 = c.query_row("SELECT COUNT(*) FROM files", [], |r| r.get(0))?;
    if files == 0 {
        return Ok(String::new());
    }
    // Longest first; shorter forms if it does not fit.
    for (folders, per_kind, hot) in [(18, 3, 8), (12, 2, 5), (8, 1, 3), (5, 1, 0)] {
        let mut s = String::new();
        let _ = writeln!(s, "# Project brief: {}\n", f.name);
        let _ = writeln!(s, "Made by awak from the repository's own files, without AI (it may miss things).");
        if !f.about.is_empty() {
            let _ = writeln!(s, "About: {}", f.about);
        }
        if !f.languages.is_empty() {
            let l: Vec<String> = f.languages.iter().map(|(n, k)| format!("{n} ({k} file{})", if *k == 1 { "" } else { "s" })).collect();
            let _ = writeln!(s, "Languages: {}.", l.join(", "));
        }
        if !f.commands.is_empty() {
            let _ = writeln!(s, "Commands:\n{}", commands_text(&f, per_kind).trim_end());
        }
        if !f.entry_points.is_empty() {
            let _ = writeln!(s, "Entry points: {}.", f.entry_points.join(", "));
        }
        if !f.agent_docs.is_empty() {
            let _ = writeln!(s, "Notes for agents: {}.", f.agent_docs.join(", "));
        }
        let main = main_folders(c, folders)?;
        if !main.is_empty() {
            let _ = writeln!(s, "Main folders (files in each):");
            for (d, n) in main {
                let p = facts::purpose(&root, c, &d);
                let _ = writeln!(s, "- {d}/ ({n}){}", if p.is_empty() { String::new() } else { format!(": {}", clip(&p, 110)) });
            }
        }
        let h = hot_of(c);
        if hot > 0 && !h.is_empty() {
            let l: Vec<&str> = h.iter().take(hot).map(|(p, _)| p.as_str()).collect();
            let _ = writeln!(s, "Changed most in the last 90 days: {}.", l.join(", "));
        }
        if s.len() <= BRIEF_MAX {
            return Ok(s);
        }
    }
    Ok(capped(String::new(), BRIEF_MAX))
}

/// `project_map`: the repository at a glance, or one folder's contents.
pub fn project_map(c: &Connection, root: &Path, path: Option<&str>) -> anyhow::Result<String> {
    let Some(dir) = path.map(|p| p.trim_matches('/')).filter(|p| !p.is_empty() && *p != ".") else {
        let mut s = brief(c)?;
        // The tree, two levels deeper than the brief's folders.
        let all = facts::folders(c)?;
        let tree: Vec<(&String, &(usize, i64))> = all.iter().filter(|(d, _)| d.matches('/').count() <= 2).collect();
        if tree.len() > 18 {
            let _ = writeln!(s, "\nAll folders (files):");
            let mut line = String::new();
            for (d, (n, _)) in tree {
                let _ = write!(line, "{d}/ ({n}), ");
            }
            s.push_str(clip(line.trim_end_matches(", "), 1800).as_str());
            s.push('\n');
        }
        s.push_str("\nproject_map with path=<folder> lists a folder's files with what each is for.\n");
        return Ok(capped(s, MAP_MAX));
    };
    if c.query_row("SELECT 1 FROM files WHERE path = ?1", [dir], |_| Ok(())).is_ok() {
        return outline(c, dir);
    }
    let all = facts::folders(c)?;
    let Some((n, lines)) = all.get(dir) else {
        return Ok(format!("No folder {dir} in the map (it may be ignored by git, hidden, or a build folder)."));
    };
    let mut s = format!("{dir}/: {n} files, {lines} lines");
    let p = facts::purpose(root, c, dir);
    if !p.is_empty() {
        let _ = write!(s, " — {p}");
    }
    s.push('\n');
    let prefix = format!("{dir}/");
    let subs: Vec<(&String, &(usize, i64))> = all.range(prefix.clone()..).take_while(|(k, _)| k.starts_with(&prefix)).filter(|(k, _)| !k[prefix.len()..].contains('/')).collect();
    if !subs.is_empty() {
        s.push_str("Folders:\n");
        for (d, (n, _)) in subs {
            let p = facts::purpose(root, c, d);
            let _ = writeln!(s, "- {}/ ({n} files){}", &d[prefix.len()..], if p.is_empty() { String::new() } else { format!(": {}", clip(&p, 100)) });
        }
    }
    let mut q = c.prepare(
        "SELECT path, lines, doc, (SELECT COUNT(*) FROM symbols WHERE file = path) FROM files
         WHERE path LIKE ?1 || '/%' AND path NOT LIKE ?1 || '/%/%' ORDER BY path",
    )?;
    let files: Vec<(String, i64, String, i64)> = q.query_map([dir], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?.collect::<rusqlite::Result<_>>()?;
    if !files.is_empty() {
        s.push_str("Files (lines, symbols):\n");
        for (i, (p, lines, doc, syms)) in files.iter().enumerate() {
            let line = format!("- {} ({lines}, {syms}){}\n", &p[prefix.len()..], if doc.is_empty() { String::new() } else { format!(": {}", clip(doc, 110)) });
            if s.len() + line.len() > MAP_MAX - 60 {
                let _ = writeln!(s, "… {} more files", files.len() - i);
                break;
            }
            s.push_str(&line);
        }
    }
    Ok(capped(s, MAP_MAX))
}

struct Sym {
    file: String,
    name: String,
    kind: String,
    start: i64,
    end: i64,
    sig: String,
    doc: String,
    parent: Option<String>,
}

fn sym(r: &rusqlite::Row) -> rusqlite::Result<Sym> {
    Ok(Sym { file: r.get(0)?, name: r.get(1)?, kind: r.get(2)?, start: r.get(3)?, end: r.get(4)?, sig: r.get(5)?, doc: r.get(6)?, parent: r.get(7)? })
}

const COLS: &str = "file, name, kind, start, end, sig, doc, parent";

fn kind_weight(k: &str) -> u8 {
    match k {
        "struct" | "enum" | "trait" | "class" | "interface" | "type" | "component" => 0,
        "fn" => 1,
        "method" => 2,
        "const" | "module" | "macro" | "union" => 3,
        _ => 5,
    }
}

/// Edit distance, for near spellings.
fn distance(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut cur = vec![i + 1];
        for (j, cb) in b.iter().enumerate() {
            cur.push((prev[j] + usize::from(ca != cb)).min(prev[j + 1] + 1).min(cur[j] + 1));
        }
        prev = cur;
    }
    prev[b.len()]
}

/// `find_symbol`: definitions by name, the best first.
pub fn find_symbol(c: &Connection, query: &str, kind: Option<&str>, limit: usize) -> anyhow::Result<String> {
    let limit = limit.clamp(1, 25);
    let q = query.trim().trim_end_matches("()");
    // Type::method, Type.method.
    let (parent, name) = match q.rsplit_once("::").or_else(|| q.rsplit_once('.').filter(|(a, _)| !a.is_empty())) {
        Some((p, n)) if !n.is_empty() => (Some(p.rsplit("::").next().unwrap_or(p).to_lowercase()), n),
        _ => (None, q),
    };
    let lower = name.to_lowercase();
    let words = crate::rag::tokens(name);
    let mut found: Vec<(u8, Sym)> = Vec::new();
    {
        let mut st = c.prepare(&format!("SELECT {COLS} FROM symbols WHERE instr(lname, ?1) > 0 LIMIT 5000"))?;
        for s in st.query_map([&lower], sym)? {
            let s = s?;
            let ln = s.name.to_lowercase();
            let score = if s.name == name {
                0
            } else if ln == lower {
                1
            } else if ln.starts_with(&lower) {
                2
            } else {
                4
            };
            found.push((score, s));
        }
    }
    // Words in any order ("review hold" → set_review_hold), and near spellings.
    if found.is_empty() && !words.is_empty() {
        let first = words.iter().max_by_key(|w| w.len()).cloned().unwrap_or_default();
        let mut st = c.prepare(&format!("SELECT {COLS} FROM symbols WHERE instr(lname, ?1) > 0 LIMIT 5000"))?;
        for s in st.query_map([&first], sym)? {
            let s = s?;
            let have = crate::rag::tokens(&s.name);
            if words.iter().all(|w| have.contains(w) || s.name.to_lowercase().contains(w.as_str())) {
                found.push((3, s));
            }
        }
    }
    if found.is_empty() && lower.chars().count() >= 4 {
        let max = (lower.chars().count() / 4).max(1);
        let mut st = c.prepare(&format!("SELECT {COLS} FROM symbols WHERE length(lname) BETWEEN ?1 AND ?2"))?;
        let n = lower.chars().count() as i64;
        for s in st.query_map(params![n - max as i64, n + max as i64], sym)? {
            let s = s?;
            if distance(&s.name.to_lowercase(), &lower) <= max {
                found.push((5, s));
            }
        }
    }
    found.retain(|(_, s)| kind.is_none_or(|k| s.kind == k) && parent.as_ref().is_none_or(|p| s.parent.as_ref().is_some_and(|sp| sp.to_lowercase() == *p)));
    // Tests after the code they test.
    let test = |x: &Sym| x.parent.as_deref() == Some("tests") || x.file.contains("test") || x.file.contains("/e2e/");
    found.sort_by(|(a, x), (b, y)| {
        (a, test(x), kind_weight(&x.kind), x.file.len(), &x.file, x.start).cmp(&(b, test(y), kind_weight(&y.kind), y.file.len(), &y.file, y.start))
    });
    // Files named so ("plugin sync" → plugin_sync.rs), when no name fits well.
    let mut s = String::new();
    if found.first().is_none_or(|(score, _)| *score >= 3) && !words.is_empty() && kind.is_none() {
        let mut st = c.prepare("SELECT path, lines, doc FROM files WHERE instr(lower(path), ?1) > 0 ORDER BY length(path), path LIMIT 200")?;
        let first = words.iter().max_by_key(|w| w.len()).cloned().unwrap_or_default();
        let files: Vec<(String, i64, String)> = st.query_map([&first], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<rusqlite::Result<_>>()?;
        for (p, lines, doc) in files
            .into_iter()
            .filter(|(p, _, _)| {
                let name = p.rsplit('/').next().unwrap_or(p).to_lowercase();
                words.iter().all(|w| name.contains(w.as_str()))
            })
            .take(3)
        {
            let _ = writeln!(s, "{p} (file, {lines} lines){}", if doc.is_empty() { String::new() } else { format!(": {}", clip(&doc, 160)) });
        }
        if !s.is_empty() {
            s.push_str("(outline <file> lists its symbols)\n");
        }
    }
    if found.is_empty() {
        if !s.is_empty() {
            return Ok(s);
        }
        return Ok(format!("No definition named like {query}. Try `search` (keywords), a shorter part of the name, or who_uses."));
    }
    let total = found.len();
    for (i, (_, x)) in found.iter().take(limit).enumerate() {
        let mut item = format!("{}:{}-{} {} {}", x.file, x.start, x.end, x.kind, if x.sig.is_empty() { &x.name } else { &x.sig });
        if let Some(p) = x.parent.as_ref().filter(|p| !x.sig.contains(p.as_str())) {
            let _ = write!(item, "  (in {p})");
        }
        item.push('\n');
        if !x.doc.is_empty() {
            let _ = writeln!(item, "    {}", clip(&x.doc, 200));
        }
        if s.len() + item.len() > FIND_MAX - 80 {
            let _ = writeln!(s, "… {} more", total - i);
            return Ok(s);
        }
        s.push_str(&item);
    }
    if total > limit {
        let _ = writeln!(s, "… {} more (narrow with kind, Type::name, or a fuller name)", total - limit);
    }
    Ok(s)
}

/// A file of the map by its path, a path's end or its name. Err: what to
/// say instead (none, or which ones).
fn which_file(c: &Connection, q: &str) -> rusqlite::Result<Result<String, String>> {
    let q = q.trim().trim_start_matches("./");
    if c.query_row("SELECT 1 FROM files WHERE path = ?1", [q], |_| Ok(())).is_ok() {
        return Ok(Ok(q.to_string()));
    }
    let tail = format!("/{q}");
    let mut st = c.prepare("SELECT path FROM files WHERE substr(path, -length(?1)) = ?1 ORDER BY length(path), path LIMIT 11")?;
    let hits: Vec<String> = st.query_map([&tail], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
    Ok(match hits.len() {
        0 => Err(format!("No file {q} in the map (it may be ignored by git, too big, or not a text file).")),
        1 => Ok(hits[0].clone()),
        _ => Err(format!("Several files match {q}; say which:\n{}", hits.iter().take(10).map(|h| format!("- {h}")).collect::<Vec<_>>().join("\n"))),
    })
}

/// A signature that already says what it is (`pub fn`, `class`, `def`).
fn says_kind(sig: &str) -> bool {
    const WORDS: &[&str] = &[
        "fn", "func", "def", "function", "class", "struct", "enum", "trait", "interface", "type", "impl", "const", "static",
        "macro_rules!", "mod", "union",
    ];
    sig.split_whitespace().take(5).any(|w| WORDS.contains(&w))
}

/// `outline`: a file's symbols with their lines, shorter forms for big files.
pub fn outline(c: &Connection, file: &str) -> anyhow::Result<String> {
    let path = match which_file(c, file)? {
        Ok(p) => p,
        Err(say) => return Ok(say),
    };
    let (lines, doc, lang): (i64, String, String) = c.query_row("SELECT lines, doc, lang FROM files WHERE path = ?1", [&path], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
    let mut head = format!("{path} ({lines} lines)");
    if !doc.is_empty() {
        let _ = write!(head, ": {}", clip(&doc, 200));
    }
    head.push('\n');
    if lang.is_empty() {
        return Ok(head + "Not a language the map reads for symbols; read the lines you need.\n");
    }
    let imports: Vec<String> = c.prepare("SELECT module FROM imports WHERE file = ?1 ORDER BY line")?.query_map([&path], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
    if !imports.is_empty() {
        let shown: Vec<String> = imports.iter().take(14).map(|m| clip(m, 50)).collect();
        let _ = writeln!(head, "Imports: {}{}", shown.join(", "), if imports.len() > 14 { format!(", … ({} in all)", imports.len()) } else { String::new() });
    }
    let syms: Vec<Sym> = c.prepare(&format!("SELECT {COLS} FROM symbols WHERE file = ?1 ORDER BY start, end DESC"))?.query_map([&path], sym)?.collect::<rusqlite::Result<_>>()?;
    if syms.is_empty() {
        return Ok(head + "No symbols found.\n");
    }
    let containers: Vec<(i64, i64)> = syms.iter().filter(|s| matches!(s.kind.as_str(), "impl" | "class" | "trait" | "interface")).map(|s| (s.start, s.end)).collect();
    let nested = |s: &Sym| s.parent.is_some() && containers.iter().any(|(a, b)| *a <= s.start && s.end <= *b && (*a, *b) != (s.start, s.end));
    // Full signatures; else shorter ones; else names only.
    for sig_len in [140usize, 70, 0] {
        let mut s = head.clone();
        for x in &syms {
            let what = if sig_len == 0 || x.sig.is_empty() { x.name.clone() } else { clip(&x.sig, sig_len) };
            let kind = if says_kind(&what) { String::new() } else { format!("{} ", x.kind) };
            let _ = writeln!(s, "{}{}-{} {kind}{what}", if nested(x) { "  " } else { "" }, x.start, x.end);
        }
        if s.len() <= OUTLINE_MAX {
            return Ok(s);
        }
    }
    // Still too long: the top level only, members counted.
    let mut s = head;
    let mut members = 0;
    for x in &syms {
        if nested(x) {
            members += 1;
            continue;
        }
        let _ = writeln!(s, "{}-{} {} {}", x.start, x.end, x.kind, x.name);
    }
    let _ = writeln!(s, "({members} methods inside the types above not listed; find_symbol Type:: for them)");
    Ok(capped(s, OUTLINE_MAX))
}

/// `who_uses`: importers of a file, or the places a name is used.
pub fn who_uses(c: &Connection, root: &Path, target: &str) -> anyhow::Result<String> {
    let looks_like_file = target.contains('/') || target.rsplit_once('.').is_some_and(|(_, e)| e.len() <= 6 && super::lang::Lang::of(target).is_some());
    if looks_like_file {
        return match which_file(c, target)? {
            Ok(p) => file_users(c, &p),
            Err(say) => Ok(say),
        };
    }
    let name = target.rsplit("::").next().unwrap_or(target).rsplit('.').next().unwrap_or(target).trim().trim_end_matches("()");
    let mut defs: Vec<(String, i64, String)> = c
        .prepare("SELECT file, start, kind FROM symbols WHERE name = ?1 AND kind != 'impl' ORDER BY file, start")?
        .query_map([name], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let mut refs: Vec<(String, i64)> = c
        .prepare("SELECT file, line FROM refs WHERE name = ?1 ORDER BY file, line")?
        .query_map([name], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    // Imports naming it (`use crate::app::{App, Shared}`, `import { api }`).
    let imports: Vec<(String, i64)> = c
        .prepare("SELECT file, line, module FROM imports WHERE instr(module, ?1) > 0 ORDER BY file, line")?
        .query_map([name], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?, r.get::<_, String>(2)?)))?
        .filter_map(|r| r.ok())
        .filter(|(_, _, m)| m.split(|ch: char| !ch.is_alphanumeric() && ch != '_').any(|w| w == name))
        .map(|(f, l, _)| (f, l))
        .collect();
    refs.extend(imports);
    refs.sort();
    refs.dedup();
    refs.retain(|(f, l)| !defs.iter().any(|(df, dl, _)| df == f && dl == l));
    if defs.is_empty() && refs.is_empty() {
        return Ok(format!("Nothing in the map uses or defines {name}. Try `search` with the name (macros, strings and dynamic calls are not tracked)."));
    }
    let mut s = String::new();
    if !defs.is_empty() {
        let shown: Vec<String> = defs.iter().take(3).map(|(f, l, k)| format!("{f}:{l} ({k})")).collect();
        let _ = writeln!(s, "Defined: {}{}", shown.join(", "), if defs.len() > 3 { format!(", and {} more", defs.len() - 3) } else { String::new() });
        defs.truncate(3);
    }
    let mut by_file: BTreeMap<&str, Vec<i64>> = BTreeMap::new();
    for (f, l) in &refs {
        by_file.entry(f).or_default().push(*l);
    }
    let _ = writeln!(s, "Used {} times in {} files (matched by name):", refs.len(), by_file.len());
    // The first places with their code, the rest as line numbers.
    let mut texts: HashMap<&str, Vec<String>> = HashMap::new();
    let mut shown = 0;
    for (f, l) in refs.iter().take(12) {
        let lines = texts.entry(f).or_insert_with(|| std::fs::read_to_string(root.join(f)).map(|t| t.lines().map(str::to_string).collect()).unwrap_or_default());
        let code = lines.get((*l as usize).saturating_sub(1)).map(|t| clip(t.trim(), 100)).unwrap_or_default();
        let _ = writeln!(s, "{f}:{l}  {code}");
        shown += 1;
    }
    if refs.len() > shown {
        let rest = &refs[shown..];
        let mut groups: BTreeMap<&str, Vec<i64>> = BTreeMap::new();
        for (f, l) in rest {
            groups.entry(f).or_default().push(*l);
        }
        s.push_str("More:\n");
        let total = groups.len();
        for (i, (f, ls)) in groups.iter().enumerate() {
            let nums: Vec<String> = ls.iter().take(10).map(|l| l.to_string()).collect();
            let line = format!("- {f}: {}{}\n", nums.join(", "), if ls.len() > 10 { format!(" (+{})", ls.len() - 10) } else { String::new() });
            if s.len() + line.len() > USES_MAX - 60 {
                let _ = writeln!(s, "… {} more files", total - i);
                break;
            }
            s.push_str(&line);
        }
    }
    Ok(capped(s, USES_MAX))
}

fn file_users(c: &Connection, path: &str) -> anyhow::Result<String> {
    let dir = format!("{}/", path.rsplit_once('/').map(|(d, _)| d).unwrap_or(""));
    let rows: Vec<(String, i64, String, bool)> = c
        .prepare("SELECT file, line, module, child FROM imports WHERE target = ?1 OR target = ?2 ORDER BY file, line")?
        .query_map(params![path, dir], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
        .collect::<rusqlite::Result<_>>()?;
    if rows.is_empty() {
        let names: Vec<String> = c
            .prepare("SELECT name FROM symbols WHERE file = ?1 AND kind != 'impl' AND parent IS NULL ORDER BY start LIMIT 6")?
            .query_map([path], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        return Ok(format!(
            "No file imports {path} (by the map's import rules). Ask who_uses for one of its names instead{}.",
            if names.is_empty() { String::new() } else { format!(": {}", names.join(", ")) }
        ));
    }
    let files: std::collections::BTreeSet<&str> = rows.iter().map(|r| r.0.as_str()).collect();
    let mut s = format!("{} files use {path}:\n", files.len());
    for (i, (f, l, m, child)) in rows.iter().enumerate() {
        let line = format!("{f}:{l}  {}{}\n", if *child { "mod " } else { "" }, clip(m, 80));
        if s.len() + line.len() > USES_MAX - 60 {
            let _ = writeln!(s, "… {} more", rows.len() - i);
            break;
        }
        s.push_str(&line);
    }
    Ok(s)
}
