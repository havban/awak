//! Where a chat's spend goes, by what woke it (`awak usage --why`): each
//! turn in a chat's log is tied to the prompt that started it (the user, a
//! timed watch, a schedule, a plugin, the crew's shared memory, a restart…)
//! and priced from the usage Claude reported at its end. Turns logged
//! before awak kept that usage are counted without a price.

use std::collections::{HashMap, VecDeque};

use chrono::{DateTime, Utc};
use serde_json::{Value, json};

use crate::app::Shared;

/// What started a turn, from its prompt.
pub fn reason(prompt: &str) -> String {
    if prompt.starts_with("awak restarted") {
        return "restart".into();
    }
    if prompt.contains("<task-notification>") {
        return "task notification".into();
    }
    let Some((who, text)) = prompt.strip_prefix("[from ").and_then(|r| r.split_once("] ")) else {
        return "user".into();
    };
    if who.starts_with("schedule watch: ") {
        "timed watch".into()
    } else if let Some(name) = who.strip_prefix("schedule ") {
        format!("schedule: {name}")
    } else if who == "awak watch" {
        "watch (a change found)".into()
    } else if who == "awak" && text.starts_with("The crew's shared memory changed") {
        "crew memory".into()
    } else {
        format!("from {who}")
    }
}

/// A turn's cost and weighted tokens (input 1, cache read 0.1, cache
/// write 1.25, output 5) from the usage logged with its end.
fn priced(e: &Value) -> Option<(f64, f64)> {
    let u = e["usage"].as_object()?;
    let n = |k: &str| u.get(k).and_then(Value::as_u64).unwrap_or(0);
    let (i, w, r, o) = (n("input_tokens"), n("cache_creation_input_tokens"), n("cache_read_input_tokens"), n("output_tokens"));
    let usd = crate::cost::turn_usd(e["model"].as_str().unwrap_or(""), i, w, r, o);
    Some((usd, i as f64 + 0.1 * r as f64 + 1.25 * w as f64 + 5.0 * o as f64))
}

#[derive(Default, Clone, Copy)]
struct Sum {
    turns: u64,
    unpriced: u64,
    usd: f64,
    weighted: f64,
}

/// One chat's turns since `since`, by reason.
fn breakdown(events: &[Value], since: DateTime<Utc>) -> HashMap<String, Sum> {
    let mut out: HashMap<String, Sum> = HashMap::new();
    let (mut open, mut queued): (Option<String>, VecDeque<String>) = (None, VecDeque::new());
    for e in events {
        let at = e["ts"].as_str().and_then(|t| DateTime::parse_from_rfc3339(t).ok()).map(|t| t.with_timezone(&Utc));
        match e["type"].as_str() {
            Some("awak_user") => {
                let why = reason(e["text"].as_str().unwrap_or(""));
                // Held for the turn under way: a turn of its own after it.
                if e["held"] == true {
                    queued.push_back(why);
                } else if open.is_none() {
                    open = Some(why);
                }
            }
            Some("result") => {
                let interim = e["subtype"] == "interim";
                let why = open.clone().unwrap_or_else(|| "task notification".into());
                if at.is_some_and(|t| t >= since) {
                    let s = out.entry(why).or_default();
                    match priced(e) {
                        Some((usd, w)) => {
                            s.usd += usd;
                            s.weighted += w;
                        }
                        None if !interim => s.unpriced += 1,
                        None => {}
                    }
                    if !interim {
                        s.turns += 1;
                    }
                }
                if !interim {
                    open = queued.pop_front();
                }
            }
            _ => {}
        }
    }
    out
}

/// The chats that cost most in the last `days` days (or the one named),
/// each with its spend by what woke it, largest first.
pub fn report(app: &Shared, days: u32, chat: Option<&str>) -> Value {
    let since = Utc::now() - chrono::Duration::days(days.max(1) as i64);
    let only = chat.and_then(|c| app.resolve(c)).map(|w| w.id);
    let mut chats = vec![];
    for w in app.list() {
        if only.as_ref().is_some_and(|o| *o != w.id) || chat.is_some() && only.is_none() {
            continue;
        }
        let text = std::fs::read_to_string(app.log_path(&w.id)).unwrap_or_default();
        let events: Vec<Value> = text.lines().filter(|l| l.contains("\"awak_user\"") || l.contains("\"result\"")).filter_map(|l| serde_json::from_str(l).ok()).collect();
        let b = breakdown(&events, since);
        let total = b.values().fold(Sum::default(), |a, s| Sum { turns: a.turns + s.turns, unpriced: a.unpriced + s.unpriced, usd: a.usd + s.usd, weighted: a.weighted + s.weighted });
        if total.turns == 0 {
            continue;
        }
        let mut reasons: Vec<(String, Sum)> = b.into_iter().collect();
        reasons.sort_by(|a, b| b.1.usd.total_cmp(&a.1.usd).then(b.1.turns.cmp(&a.1.turns)));
        let share = |s: &Sum| if total.weighted > 0.0 { s.weighted / total.weighted } else { 0.0 };
        chats.push(json!({
            "id": w.id, "name": crate::crew::title_of(app, &w), "usd": total.usd, "turns": total.turns, "unpriced": total.unpriced,
            "reasons": reasons.iter().map(|(r, s)| json!({"reason": r, "turns": s.turns, "usd": s.usd, "share": share(s), "unpriced": s.unpriced})).collect::<Vec<_>>(),
        }));
    }
    chats.sort_by(|a, b| b["usd"].as_f64().unwrap_or(0.0).total_cmp(&a["usd"].as_f64().unwrap_or(0.0)).then(b["turns"].as_u64().cmp(&a["turns"].as_u64())));
    json!({"days": days.max(1), "chats": chats})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reasons_from_prompts() {
        assert_eq!(reason("fix the login test"), "user");
        assert_eq!(reason("[from schedule watch: PROJ-7] Watch (every 5 min): is it merged?"), "timed watch");
        assert_eq!(reason("[from schedule Slack check] Check Slack"), "schedule: Slack check");
        assert_eq!(reason("[from awak] The crew's shared memory changed: read TEAM.md"), "crew memory");
        assert_eq!(reason("[from jenkins] all 4 runs finished"), "from jenkins");
        assert_eq!(reason("[from awak watch] acme/api#7 has a new review"), "watch (a change found)");
        assert_eq!(reason(crate::crew::RESUME), "restart");
    }

    /// Each turn goes to the prompt that started it; one held behind a
    /// turn is the next turn's; a turn without a prompt of awak's is
    /// Claude's own (a background task reporting back).
    #[test]
    fn turns_are_tied_to_what_started_them() {
        let now = Utc::now().to_rfc3339();
        let u = |t: &str, held: bool| json!({"type": "awak_user", "text": t, "held": held, "ts": now});
        let r = |read: u64| json!({"type": "result", "ts": now, "model": "claude-opus-5-5",
            "usage": {"input_tokens": 0, "cache_read_input_tokens": read, "cache_creation_input_tokens": 0, "output_tokens": 0}});
        let events = vec![
            u("[from schedule watch: x] look", false),
            r(1_000_000),
            u("do it", false),
            u("[from jenkins] done", true),
            r(500_000),
            r(250_000),
            r(100_000),
            json!({"type": "result", "ts": now, "result": "old, no usage"}),
        ];
        let b = breakdown(&events, Utc::now() - chrono::Duration::days(1));
        assert!((b["timed watch"].usd - 0.2).abs() < 1e-9, "1M cache reads on Opus 5.5");
        assert_eq!(b["user"].turns, 1);
        assert!((b["from jenkins"].usd - 0.05).abs() < 1e-9);
        assert_eq!((b["task notification"].turns, b["task notification"].unpriced), (2, 1));
        assert!((b["timed watch"].weighted - 100_000.0).abs() < 1e-6);
    }
}
