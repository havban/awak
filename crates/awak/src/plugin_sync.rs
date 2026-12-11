//! Claude Code plugins on every account: a plugin installed (for the user)
//! on one Claude account is copied to each account that lacks it, with its
//! marketplace and files, and turned on there when it is on where it came
//! from. Nothing is removed, a plugin turned off on an account stays off,
//! and plugins installed for one project are left alone. Each account keeps
//! them in its config folder: plugins/installed_plugins.json,
//! plugins/known_marketplaces.json (with plugins/marketplaces/<name>), the
//! files under plugins/cache/, and `enabledPlugins` in settings.json.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::app::Shared;

fn read(path: &Path) -> Value {
    std::fs::read_to_string(path).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(Value::Null)
}

/// Written whole and swapped in at once (Claude writes these files too).
fn write(path: &Path, v: &Value) -> anyhow::Result<()> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let tmp = path.with_extension("json.awak-tmp");
    std::fs::write(&tmp, serde_json::to_string_pretty(v)?)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

fn copy_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for e in std::fs::read_dir(from)? {
        let e = e?;
        let (src, dst) = (e.path(), to.join(e.file_name()));
        let t = e.file_type()?;
        if t.is_dir() {
            copy_dir(&src, &dst)?;
        } else if t.is_symlink() {
            let target = std::fs::read_link(&src)?;
            let _ = std::os::unix::fs::symlink(target, &dst);
        } else {
            std::fs::copy(&src, &dst)?;
        }
    }
    Ok(())
}

/// `path` under `from`'s folder, moved to the same place under `to`'s.
fn moved(path: &str, from: &Path, to: &Path) -> Option<PathBuf> {
    Path::new(path).strip_prefix(from).ok().map(|rest| to.join(rest))
}

/// A user-scope install of `key` in this config: its entry.
fn user_entry(installed: &Value, key: &str) -> Option<Value> {
    installed["plugins"][key].as_array()?.iter().find(|e| e["scope"] == "user").cloned()
}

/// Makes the plugins the same on these config folders (each account's);
/// returns what was copied: (plugin, folder it was copied to).
pub fn sync_dirs(dirs: &[PathBuf]) -> Vec<(String, PathBuf)> {
    let mut copied = vec![];
    // Every user-scope plugin, from the config with its newest install.
    let mut best: std::collections::BTreeMap<String, (PathBuf, Value)> = Default::default();
    for d in dirs {
        let installed = read(&d.join("plugins/installed_plugins.json"));
        for key in installed["plugins"].as_object().map(|o| o.keys().cloned().collect::<Vec<_>>()).unwrap_or_default() {
            let Some(e) = user_entry(&installed, &key) else { continue };
            let newer = best.get(&key).is_none_or(|(_, b)| e["lastUpdated"].as_str().unwrap_or("") > b["lastUpdated"].as_str().unwrap_or(""));
            if newer {
                best.insert(key, (d.clone(), e));
            }
        }
    }
    for to in dirs {
        let ip = to.join("plugins/installed_plugins.json");
        let mut installed = read(&ip);
        let mut changed = false;
        for (key, (from, entry)) in &best {
            if from == to || installed["plugins"][key].as_array().is_some_and(|a| !a.is_empty()) {
                continue;
            }
            let Some(src) = entry["installPath"].as_str() else { continue };
            let Some(dst) = moved(src, from, to) else { continue };
            // Its marketplace first: Claude finds the plugin through it.
            let market = key.rsplit('@').next().unwrap_or("").to_string();
            let mk_path = to.join("plugins/known_marketplaces.json");
            let mut known = read(&mk_path);
            if !market.is_empty() && known[&market].is_null() {
                let theirs = read(&from.join("plugins/known_marketplaces.json"));
                if let Some(mut m) = theirs.get(&market).cloned() {
                    if let Some(loc) = m["installLocation"].as_str().and_then(|l| moved(l, from, to)) {
                        if let Some(src_loc) = theirs[&market]["installLocation"].as_str()
                            && Path::new(src_loc).is_dir()
                            && !loc.exists()
                        {
                            let _ = copy_dir(Path::new(src_loc), &loc);
                        }
                        m["installLocation"] = json!(loc.display().to_string());
                    }
                    if !known.is_object() {
                        known = json!({});
                    }
                    known[&market] = m;
                    if let Err(e) = write(&mk_path, &known) {
                        tracing::warn!("plugin sync {}: {e:#}", mk_path.display());
                        continue;
                    }
                }
            }
            if Path::new(src).is_dir() && !dst.exists() && copy_dir(Path::new(src), &dst).is_err() {
                continue;
            }
            let mut e = entry.clone();
            e["installPath"] = json!(dst.display().to_string());
            if !installed.is_object() {
                installed = json!({"version": 2, "plugins": {}});
            }
            if !installed["plugins"].is_object() {
                installed["plugins"] = json!({});
            }
            installed["plugins"][key] = json!([e]);
            changed = true;
            // On where it came from: on here, unless turned off here.
            let on = read(&from.join("settings.json"))["enabledPlugins"][key] == true;
            let sp = to.join("settings.json");
            let mut settings = read(&sp);
            if on && settings["enabledPlugins"][key].is_null() {
                if !settings.is_object() {
                    settings = json!({});
                }
                if !settings["enabledPlugins"].is_object() {
                    settings["enabledPlugins"] = json!({});
                }
                settings["enabledPlugins"][key] = json!(true);
                if let Err(e) = write(&sp, &settings) {
                    tracing::warn!("plugin sync {}: {e:#}", sp.display());
                }
            }
            copied.push((key.clone(), to.clone()));
        }
        if changed && let Err(e) = write(&ip, &installed) {
            tracing::warn!("plugin sync {}: {e:#}", ip.display());
        }
    }
    copied
}

/// The plugins made the same on every account; the user is told what was copied.
pub fn sync(app: &Shared) {
    let accounts = app.accounts();
    if accounts.len() < 2 {
        return;
    }
    let mut dirs: Vec<PathBuf> = accounts.iter().map(|a| crate::ops::config_dir(app, &a.id)).collect();
    dirs.sort();
    dirs.dedup();
    let copied = sync_dirs(&dirs);
    if copied.is_empty() {
        return;
    }
    let name = |d: &Path| accounts.iter().find(|a| crate::ops::config_dir(app, &a.id) == d).map(|a| a.name.clone()).unwrap_or_else(|| d.display().to_string());
    let lines: Vec<String> = copied.iter().map(|(k, d)| format!("{k} → {}", name(d))).collect();
    app.notify(None, "Plugins copied to your other accounts".into(), lines.join(", "));
}

/// At start and every 30 minutes.
pub async fn run(app: Shared) {
    loop {
        let a = app.clone();
        let _ = tokio::task::spawn_blocking(move || sync(&a)).await;
        tokio::time::sleep(std::time::Duration::from_secs(30 * 60)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn account(dir: &Path, key: &str, market: &str, on: Option<bool>, when: &str) {
        let cache = dir.join(format!("plugins/cache/{market}/{}/1.0.0", key.split('@').next().unwrap()));
        std::fs::create_dir_all(cache.join("skills/s")).unwrap();
        std::fs::write(cache.join("skills/s/SKILL.md"), "---\nname: s\n---\n").unwrap();
        std::fs::create_dir_all(dir.join(format!("plugins/marketplaces/{market}"))).unwrap();
        std::fs::write(dir.join(format!("plugins/marketplaces/{market}/marketplace.json")), "{}").unwrap();
        write(&dir.join("plugins/installed_plugins.json"), &json!({"version": 2, "plugins": {key: [{"scope": "user", "installPath": cache.display().to_string(), "version": "1.0.0", "lastUpdated": when}]}})).unwrap();
        write(&dir.join("plugins/known_marketplaces.json"), &json!({market: {"source": {"source": "github", "repo": format!("o/{market}")}, "installLocation": dir.join(format!("plugins/marketplaces/{market}")).display().to_string()}})).unwrap();
        if let Some(on) = on {
            write(&dir.join("settings.json"), &json!({"model": "opus", "enabledPlugins": {key: on}})).unwrap();
        }
    }

    #[test]
    fn plugins_are_copied_both_ways() {
        let dir = crate::test_dir().join(format!("awak-plugsync-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (a, b) = (dir.join("a"), dir.join("b"));
        account(&a, "cf@cloudflare", "cloudflare", Some(true), "2026-12-07T00:00:00Z");
        account(&b, "jira@acme", "acme", Some(true), "2026-12-08T00:00:00Z");
        // b had turned cf off once: it stays off when copied over.
        let mut sb = read(&b.join("settings.json"));
        sb["enabledPlugins"]["cf@cloudflare"] = json!(false);
        write(&b.join("settings.json"), &sb).unwrap();
        let copied = sync_dirs(&[a.clone(), b.clone()]);
        assert_eq!(copied.len(), 2, "{copied:?}");
        // a got jira@acme: files, marketplace and switch, paths under a.
        let ia = read(&a.join("plugins/installed_plugins.json"));
        let p = ia["plugins"]["jira@acme"][0]["installPath"].as_str().unwrap().to_string();
        assert!(p.starts_with(&a.display().to_string()) && Path::new(&p).join("skills/s/SKILL.md").is_file(), "{p}");
        assert!(ia["plugins"]["cf@cloudflare"].is_array(), "its own kept");
        let ka = read(&a.join("plugins/known_marketplaces.json"));
        assert!(ka["acme"]["installLocation"].as_str().unwrap().starts_with(&a.display().to_string()) && ka["cloudflare"].is_object());
        assert!(a.join("plugins/marketplaces/acme/marketplace.json").is_file());
        let sa = read(&a.join("settings.json"));
        assert_eq!((sa["enabledPlugins"]["jira@acme"].as_bool(), sa["model"].as_str()), (Some(true), Some("opus")));
        // b got cf@cloudflare, but stays off there.
        assert!(read(&b.join("plugins/installed_plugins.json"))["plugins"]["cf@cloudflare"].is_array());
        assert_eq!(read(&b.join("settings.json"))["enabledPlugins"]["cf@cloudflare"].as_bool(), Some(false));
        // Again: nothing to do.
        assert!(sync_dirs(&[a, b]).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
