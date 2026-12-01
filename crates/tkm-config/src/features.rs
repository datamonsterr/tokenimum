//! Central registry of tokenimum feature toggles.
//!
//! Each feature is exposed as `features.<name>` (a boolean key in `[features]`)
//! and acts as a master gate ANDed with any feature-specific settings.

/// Metadata for one registered tokenimum feature.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Feature {
    /// Snake-case feature name (without the `features.` prefix).
    pub name: &'static str,
    /// Full dotted configuration key (`features.<name>`).
    pub config_key: &'static str,
    /// Short human-readable description.
    pub description: &'static str,
    /// Built-in default state.
    pub default: bool,
    /// Whether repository layers may turn this feature ON (repository layers may always turn it OFF).
    pub repo_can_enable: bool,
}

macro_rules! feature {
    ($name:literal, $config_key:literal, $default:expr, $repo_can_enable:expr, $description:literal) => {
        Feature {
            name: $name,
            config_key: $config_key,
            description: $description,
            default: $default,
            repo_can_enable: $repo_can_enable,
        }
    };
}

/// Static list of all registered features.
pub static FEATURES: &[Feature] = &[
    feature!(
        "fact_injection",
        "features.fact_injection",
        true,
        true,
        "Inject learned repository facts and context into prompts."
    ),
    feature!(
        "facts",
        "features.facts",
        true,
        true,
        "Learn and update repository facts from completed sessions."
    ),
    feature!(
        "loop_guard",
        "features.loop_guard",
        true,
        true,
        "Detect repeated failure loops and inject redirects."
    ),
    feature!(
        "prune",
        "features.prune",
        true,
        true,
        "Collect tool-usage evidence and propose tool pruning."
    ),
    feature!(
        "decisions",
        "features.decisions",
        true,
        false,
        "Send redacted digests to the decision provider (Cloudflare Clef by default, or OpenRouter)."
    ),
    feature!(
        "session_folding",
        "features.session_folding",
        true,
        true,
        "Fold completed and idle session logs into evidence."
    ),
    feature!(
        "ledger",
        "features.ledger",
        true,
        true,
        "Record token usage and priced session costs in the ledger."
    ),
    feature!(
        "host_claude",
        "features.host_claude",
        true,
        true,
        "Enable the Claude Code host adapter."
    ),
    feature!(
        "host_codex",
        "features.host_codex",
        true,
        true,
        "Enable the Codex host adapter."
    ),
    feature!(
        "host_agy",
        "features.host_agy",
        true,
        true,
        "Enable the Antigravity (agy) host adapter."
    ),
    feature!(
        "host_cursor",
        "features.host_cursor",
        true,
        true,
        "Enable the Cursor host adapter."
    ),
    feature!(
        "host_kimi",
        "features.host_kimi",
        true,
        true,
        "Enable the Kimi Code host adapter."
    ),
    feature!(
        "host_deepseek",
        "features.host_deepseek",
        true,
        true,
        "Enable the DeepSeek harness host adapter."
    ),
    feature!(
        "host_opencode",
        "features.host_opencode",
        true,
        true,
        "Enable the opencode host adapter."
    ),
    feature!(
        "host_pi",
        "features.host_pi",
        true,
        true,
        "Enable the Pi host adapter."
    ),
    // Wired by issue #41.
    feature!(
        "context_budget",
        "features.context_budget",
        false,
        true,
        "Track per-session context size, write a state file and steer compaction at the budget."
    ),
    // Wired by issue #42.
    feature!(
        "model_routing",
        "features.model_routing",
        false,
        false,
        "Route routine Anthropic API-key turns to a cheaper model via tkm proxy."
    ),
    // Wired by issue #40.
    feature!(
        "cache_keepalive",
        "features.cache_keepalive",
        false,
        false,
        "Keep idle Anthropic API-key sessions' prompt cache warm via tkm proxy."
    ),
    // Wired by issue #47.
    feature!(
        "fact_extraction_model",
        "features.fact_extraction_model",
        false,
        false,
        "Extract repository facts from redacted session evidence using Clairic."
    ),
];

/// Return all registered features in registry order.
#[must_use]
pub fn all() -> &'static [Feature] {
    FEATURES
}

/// Look up a feature by its snake-case name.
#[must_use]
pub fn find(name: &str) -> Option<&'static Feature> {
    FEATURES.iter().find(|feature| feature.name == name)
}

/// Return all registered feature names.
#[must_use]
pub fn names() -> Vec<&'static str> {
    FEATURES.iter().map(|feature| feature.name).collect()
}
