//! What tokens would cost at the API's prices, to compare: awak runs
//! Claude (and Codex) on the user's plan, which is not billed per token.
//! Prices are per million tokens, from Anthropic's published table
//! (2026-12); a cache write is 1.25x the input price (5-minute cache).
//! Codex's GPT models use OpenAI's published GPT-5 prices, which OpenAI's
//! later Codex models have kept so far (an estimate until they differ).

/// (input, output, cache read) in dollars per million tokens.
fn prices(model: &str) -> (f64, f64, f64) {
    let m = model.to_lowercase();
    let has = |s: &str| m.contains(s);
    if m.starts_with("gemini") {
        // Google's published Gemini API prices (2026-12); one it does not
        // list costs as Gemini 4 Neon, the usual one.
        if has("carbon") {
            (4.0, 20.0, 0.20)
        } else if has("hydrogen") {
            (1.5, 7.5, 0.075)
        } else if has("flash") {
            // Twice that from 2027-01-01.
            if chrono::Utc::now().timestamp() < 1_798_761_600 { (0.75, 3.75, 0.075) } else { (1.5, 7.5, 0.15) }
        } else if has("3.1-pro") {
            (2.0, 12.0, 0.20)
        } else {
            (3.0, 15.0, 0.15)
        }
    } else if has("gpt") || has("codex") || m.starts_with("o3") || m.starts_with("o4") {
        (1.25, 10.0, 0.125)
    } else if has("fable") || has("mythos") {
        if has("5-2") {
            (8.0, 40.0, 0.20)
        } else if has("5-1") {
            (10.0, 50.0, 0.25)
        } else {
            (10.0, 50.0, 1.0)
        }
    } else if has("opus-5-5") || has("opus-5-6") {
        (4.0, 20.0, 0.20)
    } else if has("opus") {
        (5.0, 25.0, 0.50)
    } else if has("sonnet-5-5") || has("sonnet-5-6") {
        (2.0, 10.0, 0.10)
    } else if has("sonnet-5") {
        (2.0, 10.0, 0.20)
    } else if has("sonnet") {
        (3.0, 15.0, 0.30)
    } else if has("haiku-5") {
        (0.10, 0.50, 0.01)
    } else if has("haiku") {
        (1.0, 5.0, 0.10)
    } else {
        // Unknown (or not reported yet): Claude Code's usual model.
        (4.0, 20.0, 0.20)
    }
}

/// A turn's cost: new input, input written to the cache, input read from
/// it, and output tokens.
pub fn turn_usd(model: &str, input: u64, cache_write: u64, cache_read: u64, output: u64) -> f64 {
    let (i, o, r) = prices(model);
    (input as f64 * i + cache_write as f64 * i * 1.25 + cache_read as f64 * r + output as f64 * o) / 1_000_000.0
}

/// What one Claude turn in a chat of `context` tokens costs at least: the
/// whole context read from the cache, and a short answer.
pub fn wake_usd(model: &str, context: u64) -> f64 {
    turn_usd(model, 0, 0, context, 200)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prices_per_model() {
        // 1M input + 1M output on Opus 5.5: $4 + $20.
        assert!((turn_usd("claude-opus-5-5", 1_000_000, 0, 0, 1_000_000) - 24.0).abs() < 1e-9);
        assert!((turn_usd("gemini-4-carbon-high", 1_000_000, 0, 1_000_000, 1_000_000) - 24.2).abs() < 1e-9);
        // A cache write is 1.25x input; a read is the model's read price.
        assert!((turn_usd("claude-sonnet-5-5", 0, 1_000_000, 1_000_000, 0) - 2.6).abs() < 1e-9);
        assert!((turn_usd("claude-opus-5-6", 1_000_000, 0, 1_000_000, 1_000_000) - 24.2).abs() < 1e-9);
        assert!((turn_usd("claude-sonnet-5", 0, 0, 1_000_000, 0) - 0.2).abs() < 1e-9);
        assert!((turn_usd("claude-fable-5-2", 1_000_000, 0, 1_000_000, 1_000_000) - 48.2).abs() < 1e-9);
        assert!((turn_usd("claude-haiku-4-5", 1_000_000, 0, 0, 0) - 1.0).abs() < 1e-9);
        assert!((turn_usd("claude-fable-5-1", 0, 0, 1_000_000, 0) - 0.25).abs() < 1e-9);
        // A wake in a 60k chat on Opus 5.5: 60k cached reads + 200 output.
        assert!((wake_usd("claude-opus-5-5", 60_000) - (0.012 + 0.004)).abs() < 1e-9);
        // A Codex model: 1M input + 1M cached + 1M output.
        assert!((turn_usd("gpt-5-codex", 1_000_000, 0, 1_000_000, 1_000_000) - 11.375).abs() < 1e-9);
    }
}
