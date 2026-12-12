//! The map on small repositories made here: building, answers and their
//! caps, incremental updates through git and without it, and the brief.

use std::path::{Path, PathBuf};

use super::*;

fn sh(dir: &Path, args: &[&str]) {
    let ok = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=Test", "-c", "user.email=test@example.com", "-c", "commit.gpgsign=false"])
        .args(args)
        .output()
        .unwrap();
    assert!(ok.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&ok.stderr));
}

fn write(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

/// A small shop: Rust, a Svelte web app, notes, a Makefile and CI.
fn shop(name: &str, with_git: bool) -> (PathBuf, PathBuf) {
    let base = crate::test_dir().join(format!("awak-map-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let root = base.join("shop");
    let data = base.join("data");
    write(&root, "Cargo.toml", "[package]\nname = \"shop\"\ndescription = \"A tiny shop.\"\n");
    write(&root, "README.md", "# Shop\n\n[![ci](https://example.com/b.svg)](https://example.com)\n\nShop sells things [online](https://example.com). It has a cart. And more.\n\nSecond paragraph.\n");
    write(&root, "CLAUDE.md", "- Build: `cargo build --release`\n- Tests: `cargo test`, then `cd web && bun run e2e`\n- Release: `deploy/release.sh v1`\n");
    write(&root, "Makefile", "build:\n\tcargo build\nlint:\n\tcargo clippy\n.PHONY: build lint\nVERSION := 1\n");
    write(&root, ".github/workflows/ci.yml", "on: push\njobs:\n  t:\n    steps:\n      - run: cargo test --all\n      - run: |\n          echo hi\n          cargo clippy -- -D warnings\n");
    write(&root, "src/main.rs", "//! Shop: where it starts.\n\nmod cart;\nuse crate::cart::Cart;\n\nfn main() {\n    let c = Cart::new();\n    c.add(1);\n}\n");
    write(&root, "src/cart.rs", "//! The shopping cart.\n\n/// Items picked so far.\npub struct Cart {\n    items: Vec<u32>,\n}\n\nimpl Cart {\n    /// An empty cart.\n    pub fn new() -> Cart {\n        Cart { items: vec![] }\n    }\n\n    /// Puts an item in.\n    pub fn add(&self, x: u32) {\n        let _ = x;\n    }\n}\n");
    write(&root, "src/order_history.rs", "//! Past orders.\npub fn list() {}\n");
    write(&root, "deploy/check.sh", "#!/usr/bin/env bash\n# Runs every check before a release. Slow.\nset -e\n");
    write(&root, "web/package.json", "{\"name\": \"web\", \"scripts\": {\"build\": \"vite build\", \"e2e\": \"playwright test\", \"dev\": \"vite\", \"postinstall\": \"x\"}}\n");
    write(&root, "web/bun.lock", "{}\n");
    write(&root, "web/src/lib/api.ts", "/** Talks to the server. */\nexport function get(path: string): Promise<string> {\n  return fetch(path).then(r => r.text())\n}\n");
    write(&root, "web/src/App.svelte", "<script lang=\"ts\">\n  import { get } from './lib/api'\n  let page = $state('')\n  async function load() { page = await get('/') }\n</script>\n\n<button onclick={load}>Load</button>\n");
    // Left out: dependencies, build output, git-ignored, too big, binary.
    write(&root, "web/node_modules/x/index.js", "export function hidden() {}\n");
    write(&root, "target/debug/build.rs", "fn hidden() {}\n");
    write(&root, ".gitignore", "secret/\n");
    write(&root, "secret/keys.rs", "fn hidden() {}\n");
    write(&root, "src/huge.rs", &"// filler line to make it big\n".repeat(12_000));
    std::fs::write(root.join("src/blob.rs"), [0u8, 159, 146, 150]).unwrap();
    if with_git {
        sh(&root, &["init", "-q"]);
        sh(&root, &["add", "-A"]);
        sh(&root, &["commit", "-qm", "first"]);
    }
    (root.canonicalize().unwrap(), data)
}

fn conn(data: &Path, root: &Path) -> Connection {
    open(&db_path(data, root)).unwrap()
}

fn count(c: &Connection, sql: &str) -> i64 {
    c.query_row(sql, [], |r| r.get(0)).unwrap()
}

#[test]
fn builds_the_map_and_answers() {
    let (root, data) = shop("answers", true);
    let r = update(&data, &root).unwrap();
    assert!(r.full && r.parsed > 0, "{r:?}");
    let c = conn(&data, &root);
    let files: Vec<String> = c.prepare("SELECT path FROM files ORDER BY path").unwrap().query_map([], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect();
    for left_out in ["node_modules", "target/", "secret/", "huge.rs", "blob.rs", ".github", ".gitignore"] {
        assert!(!files.iter().any(|f| f.contains(left_out)), "{left_out} in {files:?}");
    }
    assert!(files.contains(&"src/cart.rs".to_string()) && files.contains(&"web/src/App.svelte".to_string()));
    // Imports lead to files.
    let target = |file: &str, module: &str| -> Option<String> {
        c.query_row("SELECT target FROM imports WHERE file = ?1 AND module = ?2", [file, module], |r| r.get(0)).unwrap()
    };
    assert_eq!(target("src/main.rs", "cart").as_deref(), Some("src/cart.rs"), "mod cart;");
    assert_eq!(target("src/main.rs", "crate::cart::Cart").as_deref(), Some("src/cart.rs"));
    assert_eq!(target("web/src/App.svelte", "./lib/api").as_deref(), Some("web/src/lib/api.ts"));

    // Facts.
    let f: facts::Facts = serde_json::from_str(&meta(&c, "facts").unwrap()).unwrap();
    assert_eq!(f.about, "Shop sells things online. It has a cart.");
    assert_eq!(f.entry_points, ["src/main.rs"]);
    assert_eq!(f.agent_docs, ["CLAUDE.md"]);
    let cmds: Vec<(&str, &str)> = f.commands.iter().map(|c| (c.kind.as_str(), c.cmd.as_str())).collect();
    for want in [
        ("build", "cargo build --release"),
        ("test", "cargo test"),
        ("test", "cd web && bun run e2e"),
        ("build", "cd web && bun run build"),
        ("run", "cd web && bun run dev"),
        ("check", "make lint"),
        ("release", "deploy/release.sh v1"),
        ("ci", "cargo test --all"),
        ("ci", "cargo clippy -- -D warnings"),
    ] {
        assert!(cmds.contains(&want), "{want:?} not in {cmds:?}");
    }
    assert!(!cmds.iter().any(|c| c.1 == "cargo build"), "the notes' fuller one stands for it: {cmds:?}");
    assert!(!cmds.iter().any(|c| c.1.contains("postinstall")));

    // The tools.
    let find = answer::find_symbol(&c, "cart", None, 8).unwrap();
    assert!(find.starts_with("src/cart.rs:4-6 struct pub struct Cart"), "{find}");
    assert!(find.contains("    Items picked so far."), "{find}");
    let m = answer::find_symbol(&c, "Cart::add", None, 8).unwrap();
    assert!(m.starts_with("src/cart.rs:15-17 method pub fn add(&self, x: u32)") && m.contains("Puts an item in."), "{m}");
    assert!(answer::find_symbol(&c, "carrt", None, 8).unwrap().contains("struct pub struct Cart"), "a near spelling");
    assert!(answer::find_symbol(&c, "ADD", Some("method"), 8).unwrap().contains(":15-17"), "case-insensitive, by kind");
    assert!(answer::find_symbol(&c, "nothing_like_it", None, 8).unwrap().starts_with("No definition"));
    let by_file = answer::find_symbol(&c, "order history", None, 8).unwrap();
    assert!(by_file.starts_with("src/order_history.rs (file, 2 lines): Past orders."), "words of a file name: {by_file}");
    let o = answer::outline(&c, "cart.rs").unwrap();
    assert!(o.starts_with("src/cart.rs (18 lines): The shopping cart."), "{o}");
    assert!(o.contains("4-6 pub struct Cart") && o.contains("8-18 impl Cart") && o.contains("  15-17 pub fn add(&self, x: u32)"), "{o}");
    let o = answer::outline(&c, "web/src/App.svelte").unwrap();
    assert!(o.contains("1-7 component <App>") && o.contains("4-4 async function load()") && o.contains("Imports: ./lib/api"), "{o}");
    assert!(answer::outline(&c, "README.md").unwrap().contains("Not a language"));
    assert!(answer::outline(&c, "nope.rs").unwrap().starts_with("No file nope.rs"));
    let u = answer::who_uses(&c, &root, "add").unwrap();
    assert!(u.contains("Defined: src/cart.rs:15 (method)") && u.contains("src/main.rs:8  c.add(1);"), "{u}");
    let u = answer::who_uses(&c, &root, "src/cart.rs").unwrap();
    assert!(u.starts_with("1 files use src/cart.rs") && u.contains("src/main.rs:3  mod cart") && u.contains("src/main.rs:4  crate::cart::Cart"), "{u}");
    let u = answer::who_uses(&c, &root, "web/src/lib/api.ts").unwrap();
    assert!(u.contains("web/src/App.svelte:2"), "{u}");
    let p = answer::project_map(&c, &root, Some("src")).unwrap();
    assert!(p.contains("cart.rs (18, 4): The shopping cart.") && p.contains("main.rs (9, 1): Shop: where it starts."), "{p}");
    assert!(answer::project_map(&c, &root, Some("deploy")).unwrap().contains("check.sh (3, 0): Runs every check before a release."));
    let p = answer::project_map(&c, &root, None).unwrap();
    assert!(p.contains("# Project brief: shop") && p.contains("project_map with path="), "{p}");

    // Through `call`, as the MCP tools do: a workspace folder anywhere inside.
    let a = call(&data, &root.join("web/src").display().to_string(), "find_symbol", &json!({"name": "get"})).unwrap();
    assert!(a.contains("web/src/lib/api.ts:2-4 fn export function get(path: string): Promise<string>"), "{a}");
    let a = call(&data, "/", "outline", &json!({"file": root.join("src/cart.rs").display().to_string()})).unwrap();
    assert!(a.starts_with("src/cart.rs"), "an absolute path picks its repository: {a}");
    let _ = std::fs::remove_dir_all(root.parent().unwrap());
}

#[test]
fn updates_only_what_changed() {
    let (root, data) = shop("incremental", true);
    let first = update(&data, &root).unwrap();
    let c = conn(&data, &root);
    let built = meta(&c, "built_at").unwrap();
    // Nothing changed: nothing read, and git said so (no walk).
    let r = update(&data, &root).unwrap();
    assert_eq!((r.full, r.parsed, r.removed, r.files), (false, 0, 0, first.files), "{r:?}");
    // One file edited: only it is parsed again.
    write(&root, "src/cart.rs", &std::fs::read_to_string(root.join("src/cart.rs")).unwrap().replace("}\n}\n", "}\n\n    pub fn clear(&self) {}\n}\n"));
    let r = update(&data, &root).unwrap();
    assert_eq!((r.parsed, r.removed), (1, 0), "{r:?}");
    assert!(answer::find_symbol(&c, "clear", None, 8).unwrap().starts_with("src/cart.rs:19-19 method pub fn clear(&self)"));
    // Committed: same content, nothing to parse.
    sh(&root, &["commit", "-qam", "clear"]);
    assert_eq!(update(&data, &root).unwrap().parsed, 0);
    // A new file, not committed yet.
    write(&root, "src/pay.rs", "pub fn charge() {}\n");
    let r = update(&data, &root).unwrap();
    assert_eq!((r.parsed, r.files), (1, first.files + 1), "{r:?}");
    // Edited back while uncommitted: still noticed (it was dirty before).
    write(&root, "src/pay.rs", "pub fn charge_card() {}\n");
    assert_eq!(update(&data, &root).unwrap().parsed, 1);
    assert!(answer::find_symbol(&c, "charge", None, 8).unwrap().contains("charge_card"));
    // Renamed and deleted, committed.
    sh(&root, &["add", "-A"]);
    sh(&root, &["commit", "-qm", "pay"]);
    sh(&root, &["mv", "src/pay.rs", "src/billing.rs"]);
    sh(&root, &["rm", "-q", "web/src/lib/api.ts"]);
    sh(&root, &["commit", "-qm", "move"]);
    let r = update(&data, &root).unwrap();
    assert_eq!((r.parsed, r.removed), (1, 2), "{r:?}");
    assert_eq!(count(&c, "SELECT COUNT(*) FROM symbols WHERE file = 'src/pay.rs' OR file = 'web/src/lib/api.ts'"), 0);
    assert!(answer::find_symbol(&c, "charge_card", None, 8).unwrap().starts_with("src/billing.rs:1"));
    // The App's import no longer leads anywhere (its file went).
    assert_eq!(count(&c, "SELECT COUNT(*) FROM imports WHERE target = 'web/src/lib/api.ts'"), 0);
    // A file now ignored by git is dropped.
    write(&root, ".gitignore", "secret/\nsrc/billing.rs\n");
    sh(&root, &["rm", "-q", "--cached", "src/billing.rs"]);
    sh(&root, &["commit", "-qam", "ignore"]);
    assert_eq!(update(&data, &root).unwrap().removed, 1);
    assert_eq!(meta(&c, "built_at").unwrap(), built, "first build date kept");
    let _ = std::fs::remove_dir_all(root.parent().unwrap());
}

#[test]
fn updates_without_git_by_size_and_time() {
    let (root, data) = shop("nogit", false);
    let first = update(&data, &root).unwrap();
    assert!(first.full && first.parsed > 0);
    let r = update(&data, &root).unwrap();
    assert_eq!((r.full, r.parsed), (true, 0), "a walk, nothing read again: {r:?}");
    write(&root, "src/cart.rs", "pub struct Basket;\n");
    std::fs::remove_file(root.join("src/main.rs")).unwrap();
    let r = update(&data, &root).unwrap();
    assert_eq!((r.parsed, r.removed), (1, 1), "{r:?}");
    let c = conn(&data, &root);
    assert!(answer::find_symbol(&c, "basket", None, 8).unwrap().starts_with("src/cart.rs:1-1 struct"));
    // Same content written again (a new time): hashed, not parsed.
    write(&root, "src/cart.rs", "pub struct Basket;\n");
    assert_eq!(update(&data, &root).unwrap().parsed, 0);
    let _ = std::fs::remove_dir_all(root.parent().unwrap());
}

#[test]
fn the_brief_is_stable_and_short() {
    let (root, data) = shop("brief", true);
    update(&data, &root).unwrap();
    let c = conn(&data, &root);
    let b = meta(&c, "brief").unwrap();
    let at = meta(&c, "brief_at").unwrap();
    assert!(b.len() <= answer::BRIEF_MAX);
    for want in [
        "# Project brief: shop",
        "About: Shop sells things online. It has a cart.",
        "Languages: Rust (",
        "- build: `cargo build --release` (CLAUDE.md)",
        "- test: `cargo test` (CLAUDE.md)",
        "Entry points: src/main.rs.",
        "Notes for agents: CLAUDE.md.",
        "- src/ (",
        "- web/src/ (",
        "Changed most in the last 90 days:",
    ] {
        assert!(b.contains(want), "{want:?} not in:\n{b}");
    }
    assert!(!b.contains(&chrono::Local::now().format("%Y-%m-%d").to_string()), "no dates in it");
    // Same map, same bytes: from the stored one and made again.
    assert_eq!(answer::brief(&c).unwrap(), b);
    update(&data, &root).unwrap();
    assert_eq!(meta(&c, "brief_at").unwrap(), at, "unchanged, not rewritten");
    assert_eq!(brief_for(&data, &root.join("src").display().to_string()).as_deref(), Some(b.as_str()));
    // A code change that does not touch what the brief shows keeps it.
    write(&root, "src/cart.rs", "//! The shopping cart.\npub struct Cart;\n");
    update(&data, &root).unwrap();
    assert_eq!(meta(&c, "brief").unwrap(), b);

    // A big project still fits: many folders, commands and long notes.
    for i in 0..60 {
        write(&root, &format!("pkg{i:02}/sub/mod{i}.py"), &format!("\"\"\"Package {i} does {} things.\"\"\"\ndef f{i}(): pass\n", "many ".repeat(40)));
        write(&root, &format!("pkg{i:02}/README.md"), &format!("# P{i}\n\n{}\n", "This package is long. ".repeat(30)));
    }
    let many: String = (0..80).map(|i| format!("- `make target{i}`\n- `./scripts/s{i}.sh --test`\n")).collect();
    write(&root, "AGENTS.md", &many);
    update(&data, &root).unwrap();
    let big = meta(&c, "brief").unwrap();
    assert!(big.len() <= answer::BRIEF_MAX && big.contains("Main folders"), "{} bytes:\n{big}", big.len());
    let _ = std::fs::remove_dir_all(root.parent().unwrap());
}

#[test]
fn answers_stay_short() {
    let (root, data) = shop("caps", true);
    let mut big = String::from("//! Many functions.\n");
    for i in 0..600 {
        big.push_str(&format!("/// Does thing number {i} with a rather long description.\npub fn handle_request_number_{i}(input: &str, options: &Options, extra: Option<u32>) -> Result<String, Error> {{ helper(input) }}\n"));
    }
    write(&root, "src/many.rs", &big);
    update(&data, &root).unwrap();
    let c = conn(&data, &root);
    let o = answer::outline(&c, "src/many.rs").unwrap();
    assert!(o.len() <= 5000 && o.contains("handle_request_number_0"), "{} bytes", o.len());
    let f = answer::find_symbol(&c, "handle_request", None, 25).unwrap();
    assert!(f.len() <= 3000 && f.contains("more"), "{} bytes: {f}", f.len());
    let u = answer::who_uses(&c, &root, "helper").unwrap();
    assert!(u.len() <= 3500 && u.starts_with("Used 600 times in 1 files"), "{} bytes: {u}", u.len());
    let m = answer::project_map(&c, &root, None).unwrap();
    assert!(m.len() <= 5000);
    let _ = std::fs::remove_dir_all(root.parent().unwrap());
}

#[test]
fn imports_resolve_by_each_languages_rules() {
    let files: Vec<String> = [
        "Cargo.toml",
        "crates/core/Cargo.toml",
        "crates/core/src/lib.rs",
        "crates/core/src/db/mod.rs",
        "crates/core/src/db/pool.rs",
        "crates/app/Cargo.toml",
        "crates/app/src/main.rs",
        "crates/app/src/gui.rs",
        "crates/app/src/gui/view.rs",
        "web/src/lib/api.ts",
        "web/src/lib/Button.svelte",
        "web/src/routes/page.ts",
        "py/shop/__init__.py",
        "py/shop/models.py",
        "py/shop/api/views.py",
        "go.mod",
        "internal/db/db.go",
        "cmd/tool/main.go",
        "java/src/com/acme/model/Item.java",
        "java/src/com/acme/App.java",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    let read = |f: &str| match f {
        "crates/core/Cargo.toml" => Some("[package]\nname = \"shop-core\"\n".to_string()),
        "crates/app/Cargo.toml" => Some("[package]\nname = \"app\"\n".to_string()),
        "go.mod" => Some("module example.com/shop\n\ngo 1.22\n".to_string()),
        _ => None,
    };
    let r = Resolver::new(&files, read);
    let t = |file: &str, module: &str| r.resolve(file, module, false);
    assert_eq!(t("crates/core/src/lib.rs", "crate::db::pool::Pool").as_deref(), Some("crates/core/src/db/pool.rs"));
    assert_eq!(t("crates/core/src/db/pool.rs", "super::Conn").as_deref(), Some("crates/core/src/db/mod.rs"));
    assert_eq!(t("crates/core/src/db/mod.rs", "self::pool::{Pool,Size}").as_deref(), Some("crates/core/src/db/pool.rs"));
    assert_eq!(t("crates/app/src/main.rs", "shop_core::db::Conn").as_deref(), Some("crates/core/src/db/mod.rs"), "another crate of the workspace");
    assert_eq!(t("crates/app/src/main.rs", "std::collections::HashMap"), None);
    assert_eq!(r.resolve("crates/app/src/gui.rs", "view", true).as_deref(), Some("crates/app/src/gui/view.rs"), "mod view; in gui.rs");
    assert_eq!(t("crates/app/src/gui/view.rs", "super::super::main").as_deref(), Some("crates/app/src/main.rs"), "the crate root's main");
    assert_eq!(t("crates/core/src/lib.rs", "crate::Thing"), None, "itself");
    assert_eq!(t("crates/core/src/db/pool.rs", "crate::Thing").as_deref(), Some("crates/core/src/lib.rs"));
    assert_eq!(t("web/src/routes/page.ts", "../lib/api.js").as_deref(), Some("web/src/lib/api.ts"));
    assert_eq!(t("web/src/routes/page.ts", "$lib/Button.svelte").as_deref(), Some("web/src/lib/Button.svelte"));
    assert_eq!(t("web/src/routes/page.ts", "svelte/store"), None);
    assert_eq!(t("py/shop/api/views.py", "..models").as_deref(), Some("py/shop/models.py"));
    assert_eq!(t("py/shop/api/views.py", "shop.models").as_deref(), Some("py/shop/models.py"));
    assert_eq!(t("py/shop/api/views.py", "shop").as_deref(), Some("py/shop/__init__.py"));
    assert_eq!(t("py/shop/api/views.py", "os.path"), None);
    assert_eq!(t("cmd/tool/main.go", "example.com/shop/internal/db").as_deref(), Some("internal/db/"));
    assert_eq!(t("cmd/tool/main.go", "fmt"), None);
    assert_eq!(t("java/src/com/acme/App.java", "com.acme.model.Item").as_deref(), Some("java/src/com/acme/model/Item.java"));
    assert_eq!(t("java/src/com/acme/App.java", "com.acme.model.*").as_deref(), Some("java/src/com/acme/model/"));
    assert_eq!(t("java/src/com/acme/App.java", "java.util.List"), None);
}

#[test]
fn facts_from_notes_make_and_ci() {
    let md = "Run `cargo test --profile deploy`, then:\n\n```sh\n$ cd web && bun run e2e\nnpm ci\n```\n\nNot `git status` or `foo`.\n";
    assert_eq!(facts::doc_commands(md), ["cargo test --profile deploy", "cd web && bun run e2e", "npm ci"]);
    assert_eq!(facts::kind_of("cargo clippy --all-targets"), "check");
    assert_eq!(facts::kind_of("cargo build --release"), "build");
    assert_eq!(facts::kind_of("deploy/site/build.sh v1"), "release");
    assert_eq!(facts::kind_of("bun run e2e"), "test");
    assert_eq!(facts::first_paragraph("# T\n\n<p>x</p>\n\nOne **two** `three`. Four. Five.\nSix"), "One two three. Four.");
    assert_eq!(facts::toml_value("[a]\nname = \"x\"\n[package]\nname = \"y\"\n", "package", "name").as_deref(), Some("y"));
}

#[test]
fn not_the_home_folder() {
    if let Some(home) = std::env::var_os("HOME") {
        let home = PathBuf::from(home);
        if home.is_dir() && git(&home, &["rev-parse", "--show-toplevel"]).is_none() {
            assert_eq!(root_of(&home), None);
        }
    }
    assert_eq!(root_of(Path::new("/")), None);
}

/// The tools through awak's real MCP server loop (`awak mcp`'s, over
/// in-memory pipes instead of stdio) and the app's control socket.
#[tokio::test(flavor = "multi_thread")]
async fn the_mcp_server_answers_with_the_map() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let (root, _) = shop("mcp", true);
    let data = root.parent().unwrap().join("app");
    let app = std::sync::Arc::new(crate::app::App::load(data.clone(), "claude".into(), String::new()).unwrap());
    let now = chrono::Utc::now();
    let w: crate::app::Workspace = serde_json::from_value(json!({"id": "w1", "name": "shop", "cwd": root.join("src"), "kind": "chat",
        "permission_mode": "default", "status": "idle", "created_at": now, "updated_at": now})).unwrap();
    app.insert(w);
    let listener = crate::ipc::bind(&app.socket).await.unwrap();
    tokio::spawn(crate::ipc::serve(app.clone(), listener));
    let (mut to_server, server_in) = tokio::io::duplex(1 << 20);
    let (server_out, from_server) = tokio::io::duplex(1 << 20);
    let sock = app.socket.clone();
    tokio::spawn(async move { crate::mcp_loop(&sock, Some("w1".into()), server_in, server_out).await });
    let mut replies = BufReader::new(from_server).lines();
    let mut id = 0;
    let mut ask = async |method: &str, params: Value| -> Value {
        id += 1;
        to_server.write_all(format!("{}\n", json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})).as_bytes()).await.unwrap();
        let line = replies.next_line().await.unwrap().unwrap();
        let v: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(v["id"], id);
        v["result"].clone()
    };
    ask("initialize", json!({"protocolVersion": "2024-11-05"})).await;
    let list = ask("tools/list", json!({})).await;
    let names: Vec<&str> = list["tools"].as_array().unwrap().iter().filter_map(|t| t["name"].as_str()).collect();
    for t in ["search", "project_map", "find_symbol", "outline", "who_uses"] {
        assert!(names.contains(&t), "{t} not in {names:?}");
    }
    assert!(list["tools"].as_array().unwrap().iter().all(|t| t["inputSchema"]["type"] == "object" && t["description"].as_str().is_some_and(|d| !d.is_empty())));
    let mut call = async |name: &str, args: Value| -> String {
        let r = ask("tools/call", json!({"name": name, "arguments": args})).await;
        assert!(r["isError"] != true, "{name}: {r}");
        r["content"][0]["text"].as_str().unwrap().to_string()
    };
    let t = call("find_symbol", json!({"name": "Cart::add"})).await;
    assert!(t.starts_with("src/cart.rs:15-17 method pub fn add(&self, x: u32)") && t.len() <= 3000, "{t}");
    let t = call("outline", json!({"file": "src/cart.rs"})).await;
    assert!(t.contains("  15-17 pub fn add(&self, x: u32)") && t.len() <= 5000, "{t}");
    let t = call("who_uses", json!({"target": "Cart"})).await;
    assert!(t.contains("src/main.rs:7  let c = Cart::new();") && t.len() <= 3500, "{t}");
    let t = call("project_map", json!({})).await;
    assert!(t.starts_with("# Project brief: shop") && t.len() <= 5000, "{t}");
    let t = call("project_map", json!({"path": "web"})).await;
    assert!(t.starts_with("web/: ") && t.contains("src/ ("), "{t}");
    // The search tool is still answered as before.
    let t = call("search", json!({"query": "shopping cart"})).await;
    assert!(t.contains("src/cart.rs"), "{t}");
    let _ = std::fs::remove_dir_all(root.parent().unwrap());
}

/// The map of this repository, timed: `cargo test --profile deploy --
/// --ignored map_of_this_repository --nocapture`.
#[test]
#[ignore]
fn map_of_this_repository() {
    let root = root_of(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")).unwrap();
    let data = crate::test_dir().join(format!("awak-map-self-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&data);
    let cold = update(&data, &root).unwrap();
    let again = update(&data, &root).unwrap();
    let s = stats(&data, &root).unwrap();
    println!("cold: {cold:?}\nno-op: {again:?}\n{s:#}");
    assert!(cold.ms < 30_000 && again.ms < 2_000 && again.parsed == 0);
    assert!(s["symbols"].as_i64().unwrap() > 1000);
    let c = conn(&data, &root);
    assert!(answer::find_symbol(&c, "system_prompt", None, 3).unwrap().starts_with("crates/awak/src/app.rs:"));
    assert!(meta(&c, "brief").unwrap().len() <= answer::BRIEF_MAX);
    let _ = std::fs::remove_dir_all(&data);
}

/// Chats in a mapped repository start with its brief, the same bytes for
/// every chat there; their own name comes last. Off in Settings: no brief.
#[test]
fn chats_start_with_the_brief() {
    let (root, _) = shop("prompt", true);
    let app = std::sync::Arc::new(crate::app::App::load(root.parent().unwrap().join("app"), "claude".into(), String::new()).unwrap());
    update(&app.data, &root).unwrap();
    let now = chrono::Utc::now();
    let ws = |id: &str, cwd: PathBuf| -> crate::app::Workspace {
        serde_json::from_value(json!({"id": id, "name": id, "cwd": cwd, "kind": "chat", "permission_mode": "default", "status": "idle", "created_at": now, "updated_at": now})).unwrap()
    };
    let (a, b) = (app.system_prompt(&ws("chat-a", root.clone())), app.system_prompt(&ws("chat-b", root.join("src"))));
    assert!(a.starts_with("# Project brief: shop\n"), "{a}");
    assert!(a.contains("Before opening files, use find_symbol, outline, who_uses and search"));
    assert!(a.trim_end().ends_with("This workspace is named \"chat-a\" (id chat-a)."));
    let common = a.bytes().zip(b.bytes()).take_while(|(x, y)| x == y).count();
    assert!(a[..common].contains("Messages from other agents") && common > a.len() - 80, "only the name differs at the end");
    app.settings.lock().unwrap().project_brief = false;
    assert!(!app.system_prompt(&ws("chat-a", root.clone())).contains("Project brief"));
    let _ = std::fs::remove_dir_all(root.parent().unwrap());
}
