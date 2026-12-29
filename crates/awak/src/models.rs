//! Which model and effort a new chat starts with, and what each agent has
//! to choose from.

use crate::agent::Agent;
use crate::app::{App, Settings};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Claude Code's own names for the newest of each, and one by its full name.
pub const CLAUDE: [&str; 5] = ["opus", "claude-opus-5-6", "sonnet", "haiku", "fable"];

/// What Antigravity offers, as it said when a chat last started on it.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct Has {
    pub models: Vec<String>,
    pub efforts: Vec<String>,
}

const AGY_FILE: &str = "antigravity-models.json";

/// Keeps what a starting Antigravity chat said it has (its init event).
pub fn learn(app: &App, init: &Value) {
    let Ok(has) = serde_json::from_value::<Has>(init["has"].clone()) else { return };
    if has.models.is_empty() || agy(app) == has {
        return;
    }
    if let Ok(t) = serde_json::to_string(&has) {
        let _ = std::fs::write(app.data.join(AGY_FILE), t);
    }
    *app.agy_has.lock().unwrap() = Some(has);
}

pub fn agy(app: &App) -> Has {
    app.agy_has
        .lock()
        .unwrap()
        .get_or_insert_with(|| std::fs::read_to_string(app.data.join(AGY_FILE)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default())
        .clone()
}

/// The models to pick from (another can be typed).
pub fn choices(app: &App, agent: Agent) -> Vec<String> {
    match agent {
        Agent::Claude => CLAUDE.map(String::from).to_vec(),
        Agent::Codex => vec![],
        Agent::Antigravity => agy(app).models,
    }
}

/// The efforts a model takes ("" or none named: the agent's default model);
/// empty: it has no effort to set. Codex's is set in its config.toml.
pub fn efforts(app: &App, agent: Agent, model: &str) -> Vec<&'static str> {
    let m = model.trim().to_lowercase();
    let has = |names: &[&str]| names.iter().any(|n| m.contains(n));
    let all = crate::ops::EFFORTS.map(|e| e.0);
    let but = |out: &[&str]| all.iter().copied().filter(|e| !out.contains(e)).collect();
    match agent {
        Agent::Codex => vec![],
        // The effort is in the name ("gemini-4-neon-high").
        Agent::Antigravity if ["-low", "-medium", "-high"].iter().any(|e| m.ends_with(e)) => vec![],
        Agent::Antigravity => {
            let h = agy(app);
            // Not known until a chat ran on it.
            if h.models.is_empty() { but(&["xhigh", "max"]) } else { all.iter().copied().filter(|e| h.efforts.iter().any(|x| x == e)).collect() }
        }
        Agent::Claude if has(&["claude-3", "haiku-4", "sonnet-4-0", "sonnet-4-2", "sonnet-4-5", "opus-4-0", "opus-4-1", "opus-4-2"]) => vec![],
        Agent::Claude if has(&["opus-4-5"]) => but(&["xhigh", "max"]),
        Agent::Claude if has(&["opus-4-6", "sonnet-4-6"]) => but(&["xhigh"]),
        Agent::Claude => all.to_vec(),
    }
}

/// The model new work on an account starts with, when none is named: a quick
/// prompt's own setting, the account's, then the one for new work (those two
/// settings are Claude's names). None: the agent's own default.
pub fn default_for(s: &Settings, agent: Agent, account: &str, quick: bool) -> Option<String> {
    let claude = |m: &str| if agent == Agent::Claude { m.trim().to_string() } else { String::new() };
    let of = s.account_models.get(account).map(|m| m.trim().to_string()).unwrap_or_default();
    let all = if quick { [claude(&s.quick_model), of, String::new()] } else { [of, claude(&s.model), String::new()] };
    all.into_iter().find(|m| !m.is_empty())
}

/// The model and effort an agent uses by itself on an account, from its own
/// settings file there; None: it does not say.
pub fn own(app: &App, account: &str) -> (Option<String>, Option<String>) {
    let read = |var: &str, dir: &str, file: &str| {
        let dir = app.account_env(Some(account)).into_iter().find(|(k, _)| k == var).map_or_else(|| crate::ops::expand(dir), |(_, d)| d);
        std::fs::read_to_string(std::path::Path::new(&dir).join(file)).unwrap_or_default()
    };
    let some = |s: &str| Some(s.trim().to_string()).filter(|s| !s.is_empty());
    match app.agent_of(Some(account)) {
        Agent::Claude => {
            let v: Value = serde_json::from_str(&read("CLAUDE_CONFIG_DIR", "~/.claude", "settings.json")).unwrap_or_default();
            (v["model"].as_str().and_then(some), v["effortLevel"].as_str().and_then(some))
        }
        Agent::Codex => {
            let t = read("CODEX_HOME", "~/.codex", "config.toml");
            // Top-level keys only: up to the first [table].
            let key = |k: &str| {
                t.lines().map(str::trim).take_while(|l| !l.starts_with('[')).find_map(|l| {
                    let (n, v) = l.split_once('=')?;
                    (n.trim() == k).then(|| v.trim().trim_start_matches(['"', '\'']).split(['"', '\'']).next().and_then(some)).flatten()
                })
            };
            (key("model"), key("model_reasoning_effort"))
        }
        Agent::Antigravity => (None, None),
    }
}

/// An effort's name to show ("xhigh": Extra high).
pub fn effort_name(e: &str) -> String {
    crate::ops::EFFORTS.iter().find(|x| x.0 == e).map_or(e, |x| x.1).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn app(name: &str) -> crate::app::Shared {
        let dir = crate::test_dir().join(format!("awak-models-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("home/work")).unwrap();
        std::sync::Arc::new(App::load(dir, "claude".into(), String::new()).unwrap())
    }

    #[test]
    fn effort_only_where_it_is_supported() {
        let app = app("efforts");
        assert_eq!(efforts(&app, Agent::Claude, "").len(), 5);
        assert_eq!(efforts(&app, Agent::Claude, "claude-opus-5-6").len(), 5);
        assert_eq!(efforts(&app, Agent::Claude, "claude-haiku-4-5"), Vec::<&str>::new());
        assert_eq!(efforts(&app, Agent::Claude, "claude-haiku-5-5").len(), 5);
        assert_eq!(efforts(&app, Agent::Claude, "claude-sonnet-4-6"), ["low", "medium", "high", "max"]);
        assert!(efforts(&app, Agent::Codex, "").is_empty(), "Codex's is its own");
        assert_eq!(efforts(&app, Agent::Antigravity, ""), ["low", "medium", "high"], "before a chat said");
        // As a chat's start says, kept for the next start.
        learn(&app, &json!({"has": {"models": ["gemini-4-neon"], "efforts": ["low", "high"]}}));
        learn(&app, &json!({"model": "opus"}));
        *app.agy_has.lock().unwrap() = None;
        assert_eq!(choices(&app, Agent::Antigravity), ["gemini-4-neon"]);
        assert_eq!(efforts(&app, Agent::Antigravity, "gemini-4-neon"), ["low", "high"]);
        assert!(efforts(&app, Agent::Antigravity, "gemini-4-neon-high").is_empty(), "in its name");
    }

    #[test]
    fn an_accounts_model_then_the_one_for_new_work() {
        let mut s = Settings { model: "sonnet".into(), ..Default::default() };
        s.account_models.insert("work".into(), "opus".into());
        s.account_models.insert("agy".into(), "gemini-4-neon".into());
        let of = |s: &Settings, g, a, q| default_for(s, g, a, q).unwrap_or_default();
        assert_eq!(of(&s, Agent::Claude, "work", false), "opus");
        assert_eq!(of(&s, Agent::Claude, "default", false), "sonnet");
        assert_eq!(of(&s, Agent::Antigravity, "agy", false), "gemini-4-neon");
        assert_eq!(of(&s, Agent::Codex, "codex", false), "", "never Claude's name");
        assert_eq!(of(&s, Agent::Claude, "work", true), "opus");
        s.quick_model = "haiku".into();
        assert_eq!(of(&s, Agent::Claude, "work", true), "haiku", "quick prompts have their own");
    }

    /// What Claude Code and Codex use by themselves, from their own files.
    #[test]
    fn the_agents_own_defaults() {
        let app = app("own");
        let dir = app.data.join("home/work");
        let mut s = app.settings();
        let account = |id: &str, agent| crate::app::Account { id: id.into(), name: id.into(), config_dir: dir.display().to_string(), agent };
        s.accounts = vec![account("work", Agent::Claude), account("codex", Agent::Codex)];
        app.save_settings(s);
        assert_eq!(own(&app, "work"), (None, None));
        std::fs::write(dir.join("settings.json"), r#"{"model": "opus", "effortLevel": "high"}"#).unwrap();
        std::fs::write(dir.join("config.toml"), "model = \"gpt-x\" # mine\n[profiles.a]\nmodel_reasoning_effort = \"low\"\n").unwrap();
        assert_eq!(own(&app, "work"), (Some("opus".into()), Some("high".into())));
        assert_eq!(own(&app, "codex"), (Some("gpt-x".into()), None));
    }
}
