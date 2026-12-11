//! What one source file defines, uses and imports, read with tree-sitter
//! (no AI): symbols with their kind, lines, signature and doc comment;
//! name references (calls, types); and import lines. Definitions and
//! references come from each grammar's own `tags.scm`, plus a few patterns
//! of awak's own for what those miss (Rust constants and impl blocks,
//! TypeScript type aliases and enums, Go structs and interfaces).

use std::sync::OnceLock;

use streaming_iterator::StreamingIterator;
use tree_sitter::{Language, Node, Parser, Query, QueryCursor};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Lang {
    Rust,
    TypeScript,
    Tsx,
    JavaScript,
    Svelte,
    Python,
    Go,
    Java,
}

impl Lang {
    /// The language a file is parsed as, by its extension.
    pub fn of(path: &str) -> Option<Lang> {
        let ext = path.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase())?;
        Some(match ext.as_str() {
            "rs" => Lang::Rust,
            "ts" | "mts" | "cts" => Lang::TypeScript,
            "tsx" => Lang::Tsx,
            "js" | "jsx" | "mjs" | "cjs" => Lang::JavaScript,
            "svelte" => Lang::Svelte,
            "py" | "pyi" => Lang::Python,
            "go" => Lang::Go,
            "java" => Lang::Java,
            _ => return None,
        })
    }

    fn grammar(self) -> Language {
        match self {
            Lang::Rust => tree_sitter_rust::LANGUAGE.into(),
            Lang::TypeScript | Lang::Svelte => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
            Lang::Tsx => tree_sitter_typescript::LANGUAGE_TSX.into(),
            Lang::JavaScript => tree_sitter_javascript::LANGUAGE.into(),
            Lang::Python => tree_sitter_python::LANGUAGE.into(),
            Lang::Go => tree_sitter_go::LANGUAGE.into(),
            Lang::Java => tree_sitter_java::LANGUAGE.into(),
        }
    }

    /// The grammar's tags.scm and awak's additions to it.
    fn query_source(self) -> String {
        match self {
            Lang::Rust => format!("{}\n{RUST_EXTRA}", tree_sitter_rust::TAGS_QUERY),
            Lang::TypeScript | Lang::Tsx | Lang::Svelte => {
                format!("{}\n{}\n{TS_EXTRA}", tree_sitter_javascript::TAGS_QUERY, tree_sitter_typescript::TAGS_QUERY)
            }
            Lang::JavaScript => format!("{}\n{JS_EXTRA}", tree_sitter_javascript::TAGS_QUERY),
            Lang::Python => tree_sitter_python::TAGS_QUERY.to_string(),
            Lang::Go => format!("{}\n{GO_EXTRA}", tree_sitter_go::TAGS_QUERY),
            Lang::Java => format!("{}\n{JAVA_EXTRA}", tree_sitter_java::TAGS_QUERY),
        }
    }

    /// The compiled query, once per language (queries are thread-safe).
    fn query(self) -> Option<&'static Query> {
        static CACHE: [OnceLock<Option<Query>>; 8] = [const { OnceLock::new() }; 8];
        let i = match self {
            Lang::Rust => 0,
            Lang::TypeScript => 1,
            Lang::Tsx => 2,
            Lang::JavaScript => 3,
            Lang::Svelte => 4,
            Lang::Python => 5,
            Lang::Go => 6,
            Lang::Java => 7,
        };
        CACHE[i]
            .get_or_init(|| match Query::new(&self.grammar(), &self.query_source()) {
                Ok(q) => Some(q),
                Err(e) => {
                    tracing::warn!("map: the {self:?} query does not compile: {e}");
                    None
                }
            })
            .as_ref()
    }

    /// The name people know the language by.
    pub fn name(self) -> &'static str {
        match self {
            Lang::Rust => "Rust",
            Lang::TypeScript | Lang::Tsx => "TypeScript",
            Lang::JavaScript => "JavaScript",
            Lang::Svelte => "Svelte",
            Lang::Python => "Python",
            Lang::Go => "Go",
            Lang::Java => "Java",
        }
    }
}

const RUST_EXTRA: &str = r#"
(const_item name: (identifier) @name) @definition.constant
(static_item name: (identifier) @name) @definition.constant
(impl_item type: (_) @name) @definition.impl
(function_signature_item name: (identifier) @name) @definition.method
(call_expression function: (scoped_identifier path: (identifier) @name)) @reference.call
(call_expression function: (scoped_identifier name: (identifier) @name)) @reference.call
(type_identifier) @name @reference.type
"#;

const TS_EXTRA: &str = r#"
(class_declaration name: (type_identifier) @name) @definition.class
(type_alias_declaration name: (type_identifier) @name) @definition.type
(enum_declaration name: (identifier) @name) @definition.enum
(program (lexical_declaration (variable_declarator name: (identifier) @name) @definition.constant))
(program (export_statement (lexical_declaration (variable_declarator name: (identifier) @name) @definition.constant)))
"#;

const JS_EXTRA: &str = r#"
(program (lexical_declaration (variable_declarator name: (identifier) @name) @definition.constant))
(program (export_statement (lexical_declaration (variable_declarator name: (identifier) @name) @definition.constant)))
"#;

const GO_EXTRA: &str = r#"
(source_file (const_declaration (const_spec name: (identifier) @name) @definition.constant))
"#;

const JAVA_EXTRA: &str = r#"
(enum_declaration name: (identifier) @name) @definition.enum
(record_declaration name: (identifier) @name) @definition.class
"#;

#[derive(Clone, Debug, PartialEq)]
pub struct Symbol {
    pub name: String,
    /// fn, method, struct, enum, trait, type, class, interface, module,
    /// macro, const, impl, component.
    pub kind: String,
    /// 1-based, both included.
    pub start: u32,
    pub end: u32,
    /// The declaration up to its body, on one line.
    pub sig: String,
    /// The doc comment above it (or a Python docstring), on one line.
    pub doc: String,
    /// The type, class or impl it is in.
    pub parent: Option<String>,
}

/// A name used somewhere (a call, a type, a `new`), for who_uses.
#[derive(Clone, Debug, PartialEq)]
pub struct Reference {
    pub name: String,
    pub line: u32,
}

/// An import as written (`crate::app::App`, `./store`, `os.path`).
#[derive(Clone, Debug, PartialEq)]
pub struct Import {
    pub module: String,
    pub line: u32,
    /// Rust `mod x;`: the file is a child module, not an import.
    pub child_mod: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Parsed {
    pub symbols: Vec<Symbol>,
    pub refs: Vec<Reference>,
    pub imports: Vec<Import>,
    /// The file's own doc comment (`//!`, a module docstring, `// Package`), one line.
    pub doc: String,
}

const MAX_SIG: usize = 200;
const MAX_DOC: usize = 240;
const MAX_REFS: usize = 4000;

/// Reads one file. None: not a language awak parses, or it does not parse.
pub fn parse(path: &str, text: &str) -> Option<Parsed> {
    let lang = Lang::of(path)?;
    // A .svelte file: its <script> blocks, at their own lines (the rest
    // blanked out), read as TypeScript.
    let owned;
    let src: &str = if lang == Lang::Svelte {
        owned = svelte_script(text);
        &owned
    } else {
        text
    };
    let query = lang.query()?;
    let mut parser = Parser::new();
    parser.set_language(&lang.grammar()).ok()?;
    let tree = parser.parse(src, None)?;
    let bytes = src.as_bytes();
    let lines: Vec<&str> = src.lines().collect();
    let names = query.capture_names();
    let mut out = Parsed::default();
    let mut defs: Vec<(Symbol, usize, usize)> = Vec::new();
    let mut cursor = QueryCursor::new();
    cursor.set_match_limit(256);
    let mut matches = cursor.matches(query, tree.root_node(), bytes);
    while let Some(m) = matches.next() {
        let mut name_node = None;
        let mut role: Option<(&str, Node)> = None;
        for c in m.captures() {
            let cap = names[c.index as usize];
            if cap == "name" {
                name_node = Some(c.node);
            } else if cap.starts_with("definition.") || cap.starts_with("reference.") {
                role = Some((cap, c.node));
            }
        }
        let (Some(n), Some((cap, node))) = (name_node, role) else { continue };
        let Ok(name) = n.utf8_text(bytes) else { continue };
        let name = name.trim();
        if name.is_empty() || name.len() > 120 {
            continue;
        }
        if cap.starts_with("reference.") {
            if out.refs.len() < MAX_REFS {
                out.refs.push(Reference { name: name.to_string(), line: n.start_position().row as u32 + 1 });
            }
            continue;
        }
        let Some(kind) = kind_of(lang, cap, node, bytes) else { continue };
        let name = if kind == "impl" { impl_name(node, bytes) } else { name.to_string() };
        let sym = Symbol {
            name,
            kind: kind.to_string(),
            start: node.start_position().row as u32 + 1,
            end: node.end_position().row as u32 + 1,
            sig: signature(lang, node, bytes),
            doc: doc_of(lang, node, bytes, &lines),
            parent: None,
        };
        defs.push((sym, node.start_byte(), node.end_byte()));
    }
    // One symbol per name and place: tags.scm can match a method as a
    // function too, and a `const f = () => …` as a constant.
    defs.sort_by_key(|(s, a, b)| (*a, std::cmp::Reverse(*b), rank(&s.kind)));
    defs.dedup_by(|b, a| a.1 == b.1 && a.0.name == b.0.name);
    // The innermost type, class or impl around each symbol is its parent.
    // A function in a type is a method; in a module, still a function.
    let containers: Vec<(String, usize, usize, bool)> = defs
        .iter()
        .filter(|(s, _, _)| matches!(s.kind.as_str(), "impl" | "class" | "trait" | "interface" | "struct" | "enum" | "module"))
        .map(|(s, a, b)| (s.name.clone(), *a, *b, s.kind != "module"))
        .collect();
    for (s, a, b) in &mut defs {
        let (a, b) = (*a, *b);
        let parent = containers.iter().filter(|(_, ca, cb, _)| *ca <= a && b <= *cb && (*ca, *cb) != (a, b)).min_by_key(|(_, ca, cb, _)| cb - ca);
        s.parent = parent.map(|p| p.0.clone());
        if s.kind == "fn" && parent.is_some_and(|p| p.3) {
            s.kind = "method".into();
        }
    }
    out.symbols = defs.into_iter().map(|(s, _, _)| s).collect();
    if lang == Lang::Svelte {
        let stem = path.rsplit('/').next().unwrap_or(path).trim_end_matches(".svelte").to_string();
        out.symbols.insert(
            0,
            Symbol {
                name: stem.clone(),
                kind: "component".into(),
                start: 1,
                end: text.lines().count().max(1) as u32,
                sig: format!("<{stem}>"),
                doc: String::new(),
                parent: None,
            },
        );
    }
    out.refs.sort_by(|a, b| (a.line, &a.name).cmp(&(b.line, &b.name)));
    out.refs.dedup();
    out.imports = imports(lang, tree.root_node(), bytes);
    out.doc = file_doc(lang, text, tree.root_node(), bytes);
    Some(out)
}

/// Which of two captures of the same node wins: the more specific kind.
fn rank(kind: &str) -> u8 {
    match kind {
        "method" | "fn" => 0,
        "const" => 2,
        _ => 1,
    }
}

fn kind_of(lang: Lang, cap: &str, node: Node, bytes: &[u8]) -> Option<&'static str> {
    let k = node.kind();
    Some(match cap {
        "definition.impl" => "impl",
        "definition.method" => "method",
        "definition.function" => "fn",
        "definition.interface" if lang == Lang::Rust => "trait",
        "definition.interface" => "interface",
        // `mod x;` only names a file: not a definition worth listing.
        "definition.module" if k == "mod_item" && node.child_by_field_name("body").is_none() => return None,
        "definition.module" => "module",
        "definition.macro" => "macro",
        "definition.enum" => "enum",
        "definition.constant" => {
            // A top-level `let` (Svelte state, a mutable variable) is not a constant.
            let text = node.parent().and_then(|p| p.utf8_text(bytes).ok()).unwrap_or("");
            if matches!(lang, Lang::TypeScript | Lang::Tsx | Lang::Svelte | Lang::JavaScript) && !text.trim_start().starts_with("const") {
                return None;
            }
            // A const holding a function is a function (the tags pattern has it).
            if node.child_by_field_name("value").is_some_and(|v| matches!(v.kind(), "arrow_function" | "function_expression")) {
                return None;
            }
            "const"
        }
        "definition.type" if lang == Lang::Go => match node.child_by_field_name("type").map(|t| t.kind()) {
            Some("struct_type") => "struct",
            Some("interface_type") => "interface",
            _ => "type",
        },
        "definition.type" => "type",
        "definition.class" => match k {
            "struct_item" => "struct",
            "enum_item" => "enum",
            "union_item" => "union",
            "type_item" => "type",
            _ => "class",
        },
        _ => return None,
    })
}

/// `impl Display for Thing` is listed as `Thing`'s impl, named so.
fn impl_name(node: Node, bytes: &[u8]) -> String {
    let t = node.child_by_field_name("type").and_then(|n| n.utf8_text(bytes).ok()).unwrap_or("");
    t.split('<').next().unwrap_or(t).trim().to_string()
}

/// The declaration up to its body (`{`), whitespace squeezed.
fn signature(lang: Lang, node: Node, bytes: &[u8]) -> String {
    // Arrow functions bound to a name: the binding and the parameters.
    let body = node
        .child_by_field_name("body")
        .or_else(|| node.child_by_field_name("value").and_then(|v| v.child_by_field_name("body")));
    let end = match body {
        Some(b) if b.start_byte() > node.start_byte() => b.start_byte(),
        _ => {
            // No body (a struct with fields, a type alias): its first line.
            let text = &bytes[node.start_byte()..node.end_byte()];
            node.start_byte() + text.iter().position(|&c| c == b'\n').unwrap_or(text.len())
        }
    };
    // From `export const` / `export function` on, when it wraps this one item.
    let mut start = node.start_byte();
    let mut up = node.parent();
    while let Some(p) = up.filter(|p| matches!(p.kind(), "lexical_declaration" | "variable_declaration" | "export_statement")) {
        start = p.start_byte();
        up = p.parent();
    }
    let raw = String::from_utf8_lossy(&bytes[start..end]);
    let mut sig = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if lang == Lang::Python {
        sig = sig.trim_end_matches(':').to_string();
    }
    let sig = sig.trim_end_matches(['{', ' ', '=', ';']).trim_end_matches("=>").trim_end().to_string();
    clip(&sig, MAX_SIG)
}

/// The comment right above a definition (attributes and decorators
/// skipped), or a Python docstring; on one line.
fn doc_of(lang: Lang, node: Node, bytes: &[u8], lines: &[&str]) -> String {
    if lang == Lang::Python
        && let Some(d) = docstring(node.child_by_field_name("body"), bytes)
    {
        return d;
    }
    // A `const f = …` / `export function`: the comment is above the statement.
    let mut row = node.start_position().row;
    let mut up = node.parent();
    while let Some(p) = up {
        if !matches!(p.kind(), "lexical_declaration" | "variable_declaration" | "export_statement" | "decorated_definition") {
            break;
        }
        row = row.min(p.start_position().row);
        up = p.parent();
    }
    let mut parts: Vec<String> = Vec::new();
    let mut i = row;
    while i > 0 {
        i -= 1;
        let l = lines.get(i).map(|l| l.trim()).unwrap_or("");
        // Attributes, decorators and annotations sit between a doc and its item.
        if (lang == Lang::Rust && l.starts_with("#[")) || l.starts_with('@') {
            continue;
        }
        let is_comment = match lang {
            Lang::Python => l.starts_with('#'),
            _ => (l.starts_with("//") && !l.starts_with("//!")) || l.starts_with("/*") || l.starts_with('*') || l.ends_with("*/"),
        };
        if !is_comment || l.is_empty() {
            break;
        }
        parts.push(strip_comment(l));
    }
    parts.reverse();
    clip(parts.iter().filter(|p| !p.is_empty()).cloned().collect::<Vec<_>>().join(" ").trim(), MAX_DOC)
}

fn strip_comment(l: &str) -> String {
    l.trim_start_matches(['/', '*', '#', '!', ' '])
        .trim_end_matches("*/")
        .trim()
        .to_string()
}

fn docstring(body: Option<Node>, bytes: &[u8]) -> Option<String> {
    let first = body?.named_child(0)?;
    if first.kind() != "expression_statement" {
        return None;
    }
    let s = first.named_child(0)?;
    if s.kind() != "string" {
        return None;
    }
    let t = s.utf8_text(bytes).ok()?.trim_matches(|c| c == '"' || c == '\'' || c == 'r' || c == 'b');
    let t = t.split_whitespace().collect::<Vec<_>>().join(" ");
    (!t.is_empty()).then(|| clip(&t, MAX_DOC))
}

/// The file's own description, first sentence-ish, one line.
fn file_doc(lang: Lang, text: &str, root: Node, bytes: &[u8]) -> String {
    let mut parts = Vec::new();
    match lang {
        Lang::Rust => {
            for l in text.lines().map(str::trim) {
                if let Some(r) = l.strip_prefix("//!") {
                    parts.push(r.trim().to_string());
                } else if !l.is_empty() || !parts.is_empty() {
                    break;
                }
            }
        }
        Lang::Python => {
            if let Some(d) = docstring(Some(root), bytes) {
                return first_sentence(&d);
            }
        }
        Lang::Go => {
            // The comment above `package x`.
            let lines: Vec<&str> = text.lines().collect();
            if let Some(i) = lines.iter().position(|l| l.starts_with("package ")) {
                let mut j = i;
                while j > 0 && lines[j - 1].trim_start().starts_with("//") {
                    j -= 1;
                }
                parts = lines[j..i].iter().map(|l| strip_comment(l)).collect();
            }
        }
        Lang::Svelte => {
            // An HTML comment first in the file.
            let t = text.trim_start();
            if let Some(rest) = t.strip_prefix("<!--") {
                parts.push(rest.split("-->").next().unwrap_or("").trim().to_string());
            }
        }
        _ => {
            // A leading comment block (not a licence or a tool directive).
            for l in text.lines().map(str::trim) {
                if l.starts_with("//") || l.starts_with("/*") || l.starts_with('*') {
                    parts.push(strip_comment(l));
                } else if !l.is_empty() || !parts.is_empty() {
                    break;
                }
            }
        }
    }
    let joined = parts.join(" ");
    let low = joined.to_lowercase();
    if ["copyright", "licen", "eslint", "@ts-", "prettier", "use strict", "#!/"].iter().any(|w| low.contains(w)) {
        return String::new();
    }
    first_sentence(&joined)
}

/// A shell script's description: the comment under its `#!` line.
pub fn script_doc(path: &str, text: &str) -> String {
    if !(path.ends_with(".sh") || path.ends_with(".bash") || text.starts_with("#!/bin/") || text.starts_with("#!/usr/bin/env bash")) {
        return String::new();
    }
    let parts: Vec<String> = text
        .lines()
        .skip_while(|l| l.starts_with("#!"))
        .take_while(|l| l.starts_with('#'))
        .map(|l| l.trim_start_matches('#').trim().to_string())
        .collect();
    let joined = parts.join(" ");
    if joined.to_lowercase().contains("shellcheck") || joined.to_lowercase().contains("copyright") { String::new() } else { first_sentence(&joined) }
}

/// Up to the first full stop that ends a sentence, at most 160 chars.
pub fn first_sentence(s: &str) -> String {
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let cut = s.char_indices().find(|(i, c)| *c == '.' && s[i + 1..].starts_with(' ')).map(|(i, _)| i + 1).unwrap_or(s.len());
    clip(&s[..cut], 160)
}

pub fn clip(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        return s.to_string();
    }
    let mut out: String = s.chars().take(n.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// The imports, as written, with their lines.
fn imports(lang: Lang, root: Node, bytes: &[u8]) -> Vec<Import> {
    let mut out = Vec::new();
    let mut stack = vec![root];
    let text = |n: Node| n.utf8_text(bytes).unwrap_or("").to_string();
    let unquote = |s: String| s.trim_matches(|c| c == '"' || c == '\'' || c == '`').to_string();
    while let Some(n) = stack.pop() {
        let line = n.start_position().row as u32 + 1;
        let mut push = |module: String, child_mod: bool| {
            if !module.is_empty() && module.len() < 300 {
                out.push(Import { module, line, child_mod });
            }
        };
        match (lang, n.kind()) {
            (Lang::Rust, "use_declaration") => {
                if let Some(a) = n.child_by_field_name("argument") {
                    push(text(a).split_whitespace().collect::<String>(), false);
                }
                continue;
            }
            (Lang::Rust, "mod_item") if n.child_by_field_name("body").is_none() => {
                if let Some(a) = n.child_by_field_name("name") {
                    push(text(a), true);
                }
                continue;
            }
            (Lang::TypeScript | Lang::Tsx | Lang::JavaScript | Lang::Svelte, "import_statement" | "export_statement") => {
                if let Some(s) = n.child_by_field_name("source") {
                    push(unquote(text(s)), false);
                    continue;
                }
            }
            (Lang::TypeScript | Lang::Tsx | Lang::JavaScript | Lang::Svelte, "call_expression") => {
                let f = n.child_by_field_name("function").map(text).unwrap_or_default();
                if (f == "require" || f == "import")
                    && let Some(s) = n.child_by_field_name("arguments").and_then(|a| a.named_child(0)).filter(|a| a.kind() == "string")
                {
                    push(unquote(text(s)), false);
                }
            }
            (Lang::Python, "import_statement") => {
                let mut c = n.walk();
                for name in n.children_by_field_name("name", &mut c) {
                    let t = text(name);
                    push(t.split(" as ").next().unwrap_or("").trim().to_string(), false);
                }
                continue;
            }
            (Lang::Python, "import_from_statement") => {
                if let Some(m) = n.child_by_field_name("module_name") {
                    push(text(m), false);
                }
                continue;
            }
            (Lang::Go, "import_spec") => {
                if let Some(p) = n.child_by_field_name("path") {
                    push(unquote(text(p)), false);
                }
                continue;
            }
            (Lang::Java, "import_declaration") => {
                let t = text(n);
                let t = t.trim_start_matches("import").trim().trim_start_matches("static ").trim_end_matches(';').trim();
                push(t.to_string(), false);
                continue;
            }
            _ => {}
        }
        let mut c = n.walk();
        let kids: Vec<Node> = n.children(&mut c).collect();
        stack.extend(kids.into_iter().rev());
    }
    out.sort_by_key(|i| i.line);
    out
}

/// A .svelte file with everything outside its `<script>` blocks blanked
/// (new lines kept), so line numbers stay the file's own.
fn svelte_script(text: &str) -> String {
    let mut out: Vec<u8> = text.bytes().map(|b| if b == b'\n' { b'\n' } else { b' ' }).collect();
    let low = text.to_ascii_lowercase();
    let mut from = 0;
    while let Some(open) = low[from..].find("<script").map(|i| i + from) {
        let Some(body) = low[open..].find('>').map(|i| open + i + 1) else { break };
        let close = low[body..].find("</script>").map(|i| body + i).unwrap_or(text.len());
        out[body..close].copy_from_slice(&text.as_bytes()[body..close]);
        from = close;
    }
    String::from_utf8(out).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn find<'a>(p: &'a Parsed, name: &str) -> &'a Symbol {
        p.symbols.iter().find(|s| s.name == name).unwrap_or_else(|| panic!("{name} not in {:#?}", p.symbols))
    }

    #[test]
    fn every_query_compiles() {
        for l in [Lang::Rust, Lang::TypeScript, Lang::Tsx, Lang::JavaScript, Lang::Svelte, Lang::Python, Lang::Go, Lang::Java] {
            assert!(l.query().is_some(), "{l:?}");
        }
    }

    #[test]
    fn rust() {
        let src = r#"//! Billing: invoices and their tax.
//! More detail here.

use std::collections::HashMap;
use crate::app::{App, Shared};
mod tax;

/// Rate applied to every invoice.
pub const TAX_RATE: f64 = 0.2;

/// An invoice line.
#[derive(Debug)]
pub struct Line {
    pub amount: f64,
}

pub enum State { Draft, Sent }

/// Things that can be billed.
pub trait Billable {
    fn total(&self) -> f64;
}

impl Billable for Line {
    /// The amount with tax.
    fn total(&self) -> f64 {
        compute_tax(self.amount)
    }
}

/// Adds the tax.
pub fn compute_tax(
    amount: f64,
) -> f64 {
    amount * (1.0 + TAX_RATE)
}

macro_rules! twice { ($e:expr) => { $e * 2 } }
"#;
        let p = parse("src/billing.rs", src).unwrap();
        assert_eq!(p.doc, "Billing: invoices and their tax.");
        let f = find(&p, "compute_tax");
        assert_eq!((f.kind.as_str(), f.start, f.end), ("fn", 32, 36));
        assert_eq!(f.sig, "pub fn compute_tax( amount: f64, ) -> f64");
        assert_eq!(f.doc, "Adds the tax.");
        let l = find(&p, "Line");
        assert_eq!((l.kind.as_str(), l.doc.as_str(), l.start), ("struct", "An invoice line.", 13), "doc above the attribute");
        assert_eq!(find(&p, "State").kind, "enum");
        assert_eq!(find(&p, "Billable").kind, "trait");
        assert_eq!(find(&p, "TAX_RATE").kind, "const");
        assert_eq!(find(&p, "twice").kind, "macro");
        let total: Vec<&Symbol> = p.symbols.iter().filter(|s| s.name == "total").collect();
        assert_eq!(total.len(), 2, "the trait's and the impl's");
        let imp = total.iter().find(|s| s.start == 26).unwrap();
        assert_eq!((imp.kind.as_str(), imp.parent.as_deref(), imp.doc.as_str()), ("method", Some("Line"), "The amount with tax."));
        assert!(p.symbols.iter().any(|s| s.kind == "impl" && s.name == "Line"));
        assert!(p.refs.iter().any(|r| r.name == "compute_tax" && r.line == 27), "{:?}", p.refs);
        let mods: Vec<(&str, bool)> = p.imports.iter().map(|i| (i.module.as_str(), i.child_mod)).collect();
        assert_eq!(mods, [("std::collections::HashMap", false), ("crate::app::{App,Shared}", false), ("tax", true)]);
    }

    #[test]
    fn typescript() {
        let src = r#"import { api } from './api'
import type { User } from "../types"
export { helper } from './helper'

/** A signed-in user's session. */
export interface Session { user: User }

export type Id = string

export enum Color { Red, Green }

export const LIMIT = 10
let counter = 0

/**
 * Loads the user.
 */
export async function loadUser(id: Id): Promise<User> {
  return api.get(id)
}

// Formats a name.
export const formatName = (u: User): string => u.name

export class Store {
  /** Saves it. */
  save(x: number) { return x }
}
"#;
        let p = parse("web/src/lib/user.ts", src).unwrap();
        let f = find(&p, "loadUser");
        assert_eq!((f.kind.as_str(), f.start, f.end, f.doc.as_str()), ("fn", 18, 20, "Loads the user."));
        assert_eq!(f.sig, "export async function loadUser(id: Id): Promise<User>");
        let s = find(&p, "Session");
        assert_eq!((s.kind.as_str(), s.doc.as_str()), ("interface", "A signed-in user's session."));
        assert_eq!(find(&p, "Id").kind, "type");
        assert_eq!(find(&p, "Color").kind, "enum");
        assert_eq!(find(&p, "LIMIT").kind, "const");
        assert!(!p.symbols.iter().any(|s| s.name == "counter"), "a let is not a constant");
        let fmt = find(&p, "formatName");
        assert_eq!((fmt.kind.as_str(), fmt.doc.as_str()), ("fn", "Formats a name."));
        assert_eq!(fmt.sig, "export const formatName = (u: User): string");
        assert_eq!(find(&p, "Store").kind, "class");
        let save = find(&p, "save");
        assert_eq!((save.kind.as_str(), save.parent.as_deref(), save.doc.as_str()), ("method", Some("Store"), "Saves it."));
        let m: Vec<&str> = p.imports.iter().map(|i| i.module.as_str()).collect();
        assert_eq!(m, ["./api", "../types", "./helper"]);
        assert!(p.refs.iter().any(|r| r.name == "get" && r.line == 19), "{:?}", p.refs);
    }

    #[test]
    fn javascript_and_jsx() {
        let src = "const fs = require('fs')\n\n// Renders the app.\nfunction App() {\n  return <div>{helper()}</div>\n}\nmodule.exports = { App }\n";
        let p = parse("src/app.jsx", src).unwrap();
        let a = find(&p, "App");
        assert_eq!((a.kind.as_str(), a.start, a.doc.as_str()), ("fn", 4, "Renders the app."));
        assert_eq!(p.imports[0].module, "fs");
        assert!(p.refs.iter().any(|r| r.name == "helper"));
    }

    #[test]
    fn svelte_script_blocks() {
        let src = "<!-- The settings page. -->\n<script lang=\"ts\">\n  import { save } from './api'\n  let open = $state(false)\n  function toggle() { open = !open }\n</script>\n\n<button onclick={toggle}>x</button>\n";
        let p = parse("web/src/lib/Settings.svelte", src).unwrap();
        let c = &p.symbols[0];
        assert_eq!((c.name.as_str(), c.kind.as_str(), c.end), ("Settings", "component", 8));
        let t = find(&p, "toggle");
        assert_eq!((t.kind.as_str(), t.start), ("fn", 5));
        assert_eq!(p.imports[0].module, "./api");
        assert_eq!(p.doc, "The settings page.");
    }

    #[test]
    fn python() {
        let src = "\"\"\"Payment helpers. Second sentence.\"\"\"\nimport os.path\nfrom .models import Invoice\nfrom ..core import db as d\n\nMAX = 3\n\n# A payment provider.\nclass Provider:\n    def charge(self, amount: int) -> bool:\n        \"\"\"Charges the card.\"\"\"\n        return send(amount)\n\n@cache\ndef refund(x):\n    return x\n";
        let p = parse("pay/helpers.py", src).unwrap();
        assert_eq!(p.doc, "Payment helpers.");
        let c = find(&p, "charge");
        assert_eq!((c.kind.as_str(), c.parent.as_deref(), c.doc.as_str(), c.start, c.end), ("method", Some("Provider"), "Charges the card.", 10, 12));
        assert_eq!(c.sig, "def charge(self, amount: int) -> bool");
        assert_eq!(find(&p, "Provider").doc, "A payment provider.");
        assert_eq!(find(&p, "refund").kind, "fn");
        assert_eq!(find(&p, "MAX").kind, "const");
        let m: Vec<&str> = p.imports.iter().map(|i| i.module.as_str()).collect();
        assert_eq!(m, ["os.path", ".models", "..core"]);
        assert!(p.refs.iter().any(|r| r.name == "send" && r.line == 12));
    }

    #[test]
    fn go() {
        let src = "// Package shop sells things.\npackage shop\n\nimport (\n\t\"fmt\"\n\t\"example.com/shop/internal/db\"\n)\n\nconst Max = 5\n\n// Cart holds items.\ntype Cart struct {\n\tItems []string\n}\n\ntype Store interface {\n\tGet() int\n}\n\n// Add puts an item in.\nfunc (c *Cart) Add(x string) {\n\tfmt.Println(x)\n}\n\nfunc New() *Cart { return &Cart{} }\n";
        let p = parse("shop/cart.go", src).unwrap();
        assert_eq!(p.doc, "Package shop sells things.");
        assert_eq!(find(&p, "Cart").kind, "struct");
        assert_eq!(find(&p, "Cart").doc, "Cart holds items.");
        assert_eq!(find(&p, "Store").kind, "interface");
        assert_eq!(find(&p, "Max").kind, "const");
        let a = find(&p, "Add");
        assert_eq!((a.kind.as_str(), a.start, a.end, a.doc.as_str()), ("method", 21, 23, "Add puts an item in."));
        assert_eq!(a.sig, "func (c *Cart) Add(x string)");
        assert_eq!(find(&p, "New").kind, "fn");
        let m: Vec<&str> = p.imports.iter().map(|i| i.module.as_str()).collect();
        assert_eq!(m, ["fmt", "example.com/shop/internal/db"]);
    }

    #[test]
    fn java() {
        let src = "package com.acme.shop;\n\nimport java.util.List;\nimport com.acme.shop.model.Item;\n\n/** A shopping cart. */\npublic class Cart {\n  /** Adds one. */\n  @Override\n  public void add(Item i) {\n    items.add(i);\n  }\n}\n\nenum Size { S, M }\n";
        let p = parse("src/main/java/com/acme/shop/Cart.java", src).unwrap();
        let c = find(&p, "Cart");
        assert_eq!((c.kind.as_str(), c.doc.as_str()), ("class", "A shopping cart."));
        let a = find(&p, "add");
        assert_eq!((a.kind.as_str(), a.parent.as_deref(), a.doc.as_str(), a.start), ("method", Some("Cart"), "Adds one.", 9), "its annotation is part of it");
        assert_eq!(a.sig, "@Override public void add(Item i)");
        assert_eq!(find(&p, "Size").kind, "enum");
        let m: Vec<&str> = p.imports.iter().map(|i| i.module.as_str()).collect();
        assert_eq!(m, ["java.util.List", "com.acme.shop.model.Item"]);
    }

    #[test]
    fn not_a_language_or_garbage() {
        assert!(parse("README.md", "# hi").is_none());
        // Broken code still gives what it can, and never panics.
        let p = parse("x.rs", "fn ok() {}\nfn broken( {\n").unwrap();
        assert!(p.symbols.iter().any(|s| s.name == "ok"));
    }
}
