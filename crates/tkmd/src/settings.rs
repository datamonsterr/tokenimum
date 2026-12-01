//! Effective settings the daemon needs, derived from the layered configuration (SPEC 10.2).
//!
//! Settings are resolved when a session starts (not on `tool_done`) and stored with the session.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use tkm_config::config::{EffectiveConfig, Layer, LoadInputs, load};
use tkm_config::paths::Paths;
use tkm_core::facts::FactsConfig;
use tkm_core::inject;
use tkm_core::loopguard::LoopConfig;
use tkm_core::prune::{PruneConfig, PruneMode};
use tkm_decide::config::{ChainModel, DecideConfig, DecideProvider};

/// `loop.mode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoopMode {
    /// Loop guard disabled.
    Off,
    /// Decisions are recorded, nothing is injected.
    Shadow,
    /// Redirects are injected (once the answering model is calibrated).
    Redirect,
}

/// Configured integration level for one host.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum HostLevel {
    /// Select the host's standard integration.
    #[default]
    Auto,
    /// Use native hooks.
    Hooks,
    /// Use the host shim.
    Shim,
    /// Read session logs without live integration.
    FoldOnly,
}

/// Per-host integration settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HostSettings {
    /// Whether this host is enabled.
    pub enabled: bool,
    /// Requested integration level.
    pub level: HostLevel,
}

/// Context budget settings (`features.context_budget`, `context_budget.*`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ContextBudgetConfig {
    /// Master gate (`features.context_budget`).
    pub enabled: bool,
    /// Token threshold at which state is written and compaction/restart is steered.
    pub threshold_tokens: u64,
    /// Hysteresis drop below `threshold_tokens` before re-arming.
    pub hysteresis_tokens: u64,
    /// Fraction of `threshold_tokens` at which hosts with native auto-compaction steer preparation.
    pub prepare_ratio: f64,
}

impl Default for ContextBudgetConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            threshold_tokens: 100_000,
            hysteresis_tokens: 20_000,
            prepare_ratio: 0.85,
        }
    }
}

impl Default for HostSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            level: HostLevel::Auto,
        }
    }
}

/// Per-harness host settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoutingPair {
    /// Optional harness name (e.g. `claude`). `None` applies to all opted-in harnesses.
    pub host: Option<String>,
    /// Strong model identifier to match.
    pub strong: String,
    /// Cheaper model identifier to route to.
    pub cheap: String,
}

impl RoutingPair {
    /// Parses `<host>:<strong_model>=<cheap_model>` or `<strong_model>=<cheap_model>`.
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        let (left, cheap) = trimmed.split_once('=')?;
        let cheap = cheap.trim();
        if cheap.is_empty() {
            return None;
        }
        if let Some((host, strong)) = left.split_once(':') {
            let host = host.trim();
            let strong = strong.trim();
            if host.is_empty() || strong.is_empty() {
                return None;
            }
            Some(Self {
                host: Some(host.to_owned()),
                strong: strong.to_owned(),
                cheap: cheap.to_owned(),
            })
        } else {
            let strong = left.trim();
            if strong.is_empty() {
                return None;
            }
            Some(Self {
                host: None,
                strong: strong.to_owned(),
                cheap: cheap.to_owned(),
            })
        }
    }
}

/// Per-turn proxy model routing settings (`routing.*`).
#[derive(Debug, Clone)]
pub struct RoutingConfig {
    /// Harnesses opted in to per-turn model routing (`routing.hosts`).
    pub hosts: Vec<String>,
    /// Configured strong -> cheap model pairs (`routing.pairs`).
    pub pairs: Vec<RoutingPair>,
    /// Minimum Clef confidence required to downgrade a routine turn (`routing.min_confidence`).
    pub min_confidence: f64,
    /// Maximum time in milliseconds to wait for a routing decision (`routing.timeout_ms`).
    pub timeout_ms: u64,
    /// Role and mode markers that never downgrade (`routing.always_strong`).
    pub always_strong: Vec<String>,
}

impl Default for RoutingConfig {
    fn default() -> Self {
        Self {
            hosts: Vec::new(),
            pairs: vec![RoutingPair {
                host: Some("claude".to_owned()),
                strong: "claude-opus-5-5".to_owned(),
                cheap: "claude-sonnet-5-5".to_owned(),
            }],
            min_confidence: 0.85,
            timeout_ms: 300,
            always_strong: vec![
                "orchestrator".to_owned(),
                "conductor".to_owned(),
                "pr-reviewer".to_owned(),
                "planner".to_owned(),
                "reviewer".to_owned(),
                "plan_mode".to_owned(),
                "first_turn".to_owned(),
            ],
        }
    }
}

/// Settings read by the daemon.
#[derive(Debug, Clone)]
#[allow(clippy::struct_excessive_bools)]
pub struct Settings {
    /// Host-specific settings, keyed by host wire name.
    pub hosts: std::collections::HashMap<String, HostSettings>,
    /// `loop.mode`.
    pub loop_mode: LoopMode,
    /// Loop guard thresholds (`loop.*` over the `loop.level` preset).
    pub loop_cfg: LoopConfig,
    /// `loop.escalate_command`.
    pub escalate_command: Option<String>,
    /// `inject.enabled`.
    pub inject_enabled: bool,
    /// Inject budget (`inject.max_tokens`, `inject.memory`, `facts.max_*`).
    pub inject: inject::Config,
    /// Whether repository facts are collected and injected.
    pub facts_enabled: bool,
    /// Whether model-based fact extraction (`features.fact_extraction_model`) is enabled.
    pub fact_extraction_model_enabled: bool,
    /// Whether session logs are folded into evidence.
    pub session_folding_enabled: bool,
    /// Whether session usage is recorded in the ledger.
    pub ledger_enabled: bool,
    /// Whether cache keep-alive (`features.cache_keepalive`) is enabled.
    pub cache_keepalive_enabled: bool,
    /// Whether per-turn model routing (`features.model_routing`) is enabled.
    pub model_routing_enabled: bool,
    /// Model routing settings (`routing.*`).
    pub routing: RoutingConfig,
    /// Local HTTP pass-through proxy port on `127.0.0.1`.
    pub proxy_port: u16,
    /// Upstream Anthropic API base URL.
    pub anthropic_upstream: String,
    /// Harnesses opted in to cache keep-alive (`keepalive.hosts`).
    pub keepalive_hosts: Vec<String>,
    /// Maximum idle duration before keep-alive stops (`keepalive.idle_limit`).
    pub keepalive_idle_limit: std::time::Duration,
    /// Lead time before cache TTL expiry to send a keep-alive ping (`keepalive.margin`).
    pub keepalive_margin: std::time::Duration,
    /// Maximum cumulative ping spend per idle period as a fraction of one avoided rewrite.
    pub keepalive_max_spend_ratio: f64,
    /// Fact lifecycle settings.
    pub facts: FactsConfig,
    /// Pruning evidence settings.
    pub prune: PruneConfig,
    /// Session integration modes.
    pub otherskill_mode: tkm_integrations::detect::Mode,
    /// Session orchestrator integration mode.
    pub superorchestrator_mode: tkm_integrations::detect::Mode,
    /// Local cache-aware model prices.
    pub pricing: tkm_core::ledger::PriceTable,
    /// Minimum elapsed days in the initial shadow window.
    pub shadow_days: u64,
    /// Minimum distinct judged turns in the initial shadow window.
    pub shadow_turns: u64,
    /// Decision client settings.
    pub decide: DecideConfig,
    /// How long `prompt` waits for relevance scoring before using the cached default block.
    pub relevance_timeout_ms: u64,
    /// Context budget settings.
    pub context_budget: ContextBudgetConfig,
    /// Problems found while loading configuration, for `errors.log`.
    pub config_errors: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        let facts = FactsConfig::default();
        Self {
            hosts: std::collections::HashMap::new(),
            loop_mode: LoopMode::Redirect,
            loop_cfg: LoopConfig::default(),
            escalate_command: None,
            inject_enabled: true,
            inject: inject::Config {
                max_tokens: 600,
                max_facts: facts.max_facts,
                max_fact_tokens: facts.max_tokens,
                memory: true,
            },
            facts_enabled: true,
            fact_extraction_model_enabled: false,
            session_folding_enabled: true,
            ledger_enabled: true,
            cache_keepalive_enabled: false,
            model_routing_enabled: false,
            routing: RoutingConfig::default(),
            proxy_port: 7879,
            anthropic_upstream: "https://api.anthropic.com".to_owned(),
            keepalive_hosts: Vec::new(),
            keepalive_idle_limit: std::time::Duration::from_hours(3),
            keepalive_margin: std::time::Duration::from_secs(30),
            keepalive_max_spend_ratio: 0.5,
            facts,
            prune: PruneConfig::default(),
            otherskill_mode: tkm_integrations::detect::Mode::Auto,
            superorchestrator_mode: tkm_integrations::detect::Mode::Auto,
            shadow_days: 14,
            shadow_turns: 200,
            decide: DecideConfig::default(),
            pricing: tkm_core::ledger::PriceTable::default(),
            relevance_timeout_ms: 1_200,
            context_budget: ContextBudgetConfig::default(),
            config_errors: Vec::new(),
        }
    }
}

fn explicit(config: &EffectiveConfig, key: &str) -> bool {
    config
        .source(key)
        .is_some_and(|layer| layer != Layer::Default)
}

fn int(config: &EffectiveConfig, key: &str) -> Option<i64> {
    config.get_int(key)
}

fn unsigned<T: TryFrom<i64>>(config: &EffectiveConfig, key: &str) -> Option<T> {
    int(config, key).and_then(|v| T::try_from(v).ok())
}

fn parse_duration(raw: &str) -> Option<std::time::Duration> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(v) = trimmed
        .strip_suffix("ms")
        .and_then(|s| s.trim().parse::<u64>().ok())
    {
        return Some(std::time::Duration::from_millis(v));
    }
    if let Some(v) = trimmed
        .strip_suffix('s')
        .and_then(|s| s.trim().parse::<u64>().ok())
    {
        return Some(std::time::Duration::from_secs(v));
    }
    if let Some(v) = trimmed
        .strip_suffix('m')
        .and_then(|s| s.trim().parse::<u64>().ok())
    {
        return Some(std::time::Duration::from_secs(v.saturating_mul(60)));
    }
    if let Some(v) = trimmed
        .strip_suffix('h')
        .and_then(|s| s.trim().parse::<u64>().ok())
    {
        return Some(std::time::Duration::from_secs(v.saturating_mul(3600)));
    }
    trimmed
        .parse::<u64>()
        .ok()
        .map(std::time::Duration::from_secs)
}

impl Settings {
    /// Maps an effective configuration onto daemon settings.
    pub fn from_config(config: &EffectiveConfig) -> Self {
        let mut out = Self {
            config_errors: config.errors.iter().map(ToString::to_string).collect(),
            ..Self::default()
        };

        for host in [
            "claude", "codex", "agy", "cursor", "kimi", "deepseek", "opencode", "pi",
        ] {
            let feature_enabled = config
                .get_bool(&format!("features.host_{host}"))
                .unwrap_or(true);
            let enabled = config
                .get_bool(&format!("hosts.{host}.enabled"))
                .unwrap_or(true)
                && feature_enabled;
            let level = match config.get_str(&format!("hosts.{host}.level")) {
                Some("hooks") => HostLevel::Hooks,
                Some("shim") => HostLevel::Shim,
                Some("fold-only") => HostLevel::FoldOnly,
                _ => HostLevel::Auto,
            };
            out.hosts
                .insert(host.to_owned(), HostSettings { enabled, level });
        }
        out.otherskill_mode = config
            .get_str("integrations.otherskill")
            .and_then(|s| s.parse().ok())
            .unwrap_or_default();
        out.superorchestrator_mode = config
            .get_str("integrations.superorchestrator")
            .and_then(|s| s.parse().ok())
            .unwrap_or_default();
        out.loop_mode = if config.get_bool("features.loop_guard") == Some(false) {
            LoopMode::Off
        } else {
            match config.get_str("loop.mode") {
                Some("off") => LoopMode::Off,
                Some("shadow") => LoopMode::Shadow,
                _ => LoopMode::Redirect,
            }
        };
        let mut lc = LoopConfig::preset(config.get_str("loop.level").unwrap_or("default"));
        macro_rules! over_int {
            ($key:literal, $field:ident) => {
                if explicit(config, $key)
                    && let Some(v) = unsigned(config, $key)
                {
                    lc.$field = v;
                }
            };
        }
        macro_rules! over_float {
            ($key:literal, $field:ident) => {
                if explicit(config, $key)
                    && let Some(v) = config.get_float($key)
                {
                    lc.$field = v;
                }
            };
        }
        over_int!("loop.min_turns", min_turns);
        over_int!("loop.gate_min_turns", gate_min_turns);
        over_int!("loop.gate_error_outputs", gate_error_outputs);
        over_int!("loop.edit_churn", edit_churn);
        over_int!("loop.envelope_min_samples", envelope_min_samples);
        over_int!("loop.redirects_per_turn", redirects_per_turn);
        over_float!("loop.stagnation", stagnation);
        over_float!("loop.envelope_margin", envelope_margin);
        over_float!("loop.backstop_mult", backstop_mult);
        if explicit(config, "loop.envelope_pct")
            && let Some(v) = config
                .get_int("loop.envelope_pct")
                .and_then(|v| u32::try_from(v).ok())
        {
            lc.envelope_pct = f64::from(v);
        }
        out.loop_cfg = lc;
        out.escalate_command = config
            .get_str("loop.escalate_command")
            .filter(|c| !c.trim().is_empty())
            .map(str::to_owned);

        out.inject_enabled = config.get_bool("inject.enabled").unwrap_or(true)
            && config.get_bool("features.fact_injection").unwrap_or(true);
        if let Some(v) = unsigned(config, "inject.max_tokens") {
            out.inject.max_tokens = v;
        }
        if let Some(v) = config.get_bool("inject.memory") {
            out.inject.memory = v;
        }

        out.facts_enabled = config.get_bool("facts.enabled").unwrap_or(true)
            && config.get_bool("features.facts").unwrap_or(true);
        out.session_folding_enabled = config.get_bool("features.session_folding").unwrap_or(true);
        out.ledger_enabled = config.get_bool("ledger.enabled").unwrap_or(true)
            && config.get_bool("features.ledger").unwrap_or(true);
        out.cache_keepalive_enabled = config.get_bool("features.cache_keepalive").unwrap_or(false);
        out.model_routing_enabled = config.get_bool("features.model_routing").unwrap_or(false);
        if let Some(hosts) = config.get_list("routing.hosts") {
            out.routing.hosts = hosts.to_vec();
        }
        if let Some(pairs) = config.get_list("routing.pairs") {
            out.routing.pairs = pairs
                .iter()
                .filter_map(|raw| RoutingPair::parse(raw))
                .collect();
        }
        if let Some(min_conf) = config.get_float("routing.min_confidence") {
            out.routing.min_confidence = min_conf;
        }
        if let Some(timeout_ms) = unsigned::<u64>(config, "routing.timeout_ms") {
            out.routing.timeout_ms = timeout_ms;
        }
        if let Some(always_strong) = config.get_list("routing.always_strong") {
            out.routing.always_strong = always_strong.to_vec();
        }
        if let Some(port) = unsigned::<u16>(config, "proxy.port") {
            out.proxy_port = port;
        }
        if let Some(upstream) = config.get_str("proxy.anthropic.upstream")
            && !upstream.trim().is_empty()
        {
            upstream
                .trim_end_matches('/')
                .clone_into(&mut out.anthropic_upstream);
        }
        if let Some(hosts) = config.get_list("keepalive.hosts") {
            out.keepalive_hosts = hosts.to_vec();
        }
        if let Some(limit) = config
            .get_str("keepalive.idle_limit")
            .and_then(parse_duration)
        {
            out.keepalive_idle_limit = limit;
        }
        if let Some(margin) = config.get_str("keepalive.margin").and_then(parse_duration) {
            out.keepalive_margin = margin;
        }
        if let Some(ratio) = config.get_float("keepalive.max_spend_ratio") {
            out.keepalive_max_spend_ratio = ratio;
        }
        let facts = &mut out.facts;
        if let Some(v) = unsigned(config, "facts.promote_confirmations") {
            facts.promote_confirmations = v;
        }
        if let Some(v) = config.get_float("facts.recency_decay") {
            facts.recency_decay = v;
        }
        if let Some(v) = config.get_float("facts.contradiction_weight") {
            facts.contradiction_weight = v;
        }
        if let Some(v) = config.get_float("facts.fire_gate") {
            facts.fire_gate = v;
        }
        if let Some(v) = unsigned(config, "facts.fire_min_sessions") {
            facts.fire_min_sessions = v;
        }
        if let Some(v) = unsigned(config, "facts.max_facts") {
            facts.max_facts = v;
        }
        if let Some(v) = unsigned(config, "facts.max_tokens") {
            facts.max_tokens = v;
        }
        out.inject.max_facts = out.facts.max_facts;
        out.inject.max_fact_tokens = out.facts.max_tokens;

        if let Some(v) = unsigned(config, "prune.evidence_prompts") {
            out.prune.evidence_prompts = v;
        }
        if let Some(v) = unsigned(config, "prune.min_sessions") {
            out.prune.min_sessions = v;
        }
        if let Some(v) = unsigned(config, "prune.sessions_any") {
            out.prune.sessions_any = v;
        }
        if let Some(v) = unsigned(config, "prune.quiet_minutes") {
            out.prune.quiet_minutes = v;
        }
        if let Some(protect) = config.get_list("prune.protect") {
            out.prune.protect = protect.to_vec();
        }
        out.prune.mode = if config.get_bool("features.prune") == Some(false) {
            PruneMode::Off
        } else {
            match config.get_str("prune.mode") {
                Some("off") => PruneMode::Off,
                Some("report") => PruneMode::Report,
                Some("apply") => PruneMode::Apply,
                _ => PruneMode::Propose,
            }
        };

        if let Some(v) = unsigned(config, "calibration.shadow_days") {
            out.shadow_days = v;
        }
        if let Some(v) = unsigned(config, "calibration.shadow_turns") {
            out.shadow_turns = v;
        }
        out.decide.enabled = config
            .get_bool("decide.enabled")
            .unwrap_or(out.decide.enabled)
            && config.get_bool("features.decisions").unwrap_or(true);
        if let Some(v) = config.get_str("decide.provider") {
            out.decide.backend = match v {
                "openrouter" => DecideProvider::OpenRouter,
                _ => DecideProvider::Cloudflare,
            };
        }
        if let Some(v) = config.get_str("decide.cloudflare.flash_model") {
            v.clone_into(&mut out.decide.cloudflare.flash_model);
        }
        if let Some(v) = config.get_str("decide.cloudflare.model") {
            v.clone_into(&mut out.decide.cloudflare.model);
        }
        if let Some(v) = config.get_str("decide.cloudflare.clairic_model") {
            v.clone_into(&mut out.decide.cloudflare.clairic_model);
        }
        if let Some(v) = config.get_float("decide.cloudflare.escalate_below") {
            out.decide.cloudflare.escalate_below = v;
        }
        if let Some(v) = config.get_str("decide.cloudflare.key_file") {
            v.clone_into(&mut out.decide.cloudflare.key_file);
        }
        if let Some(v) = config.get_bool("decide.agreement") {
            out.decide.agreement = v;
        }
        if let Some(v) = config.get_float("decide.budget_daily_usd") {
            out.decide.daily_cap_usd = v;
        }
        if let Some(v) = config.get_float("decide.budget_session_usd") {
            out.decide.session_cap_usd = v;
        }
        // The registry default names undated slugs that the client rejects; only an explicit chain
        // replaces the client's own pinned default.
        if explicit(config, "decide.chain")
            && let Some(list) = config.get_list("decide.chain").filter(|l| !l.is_empty())
        {
            out.decide.chain = list
                .iter()
                .map(|slug| ChainModel {
                    slug: slug.clone(),
                    free_probe: slug.ends_with(":free"),
                })
                .collect();
        }
        out.context_budget.enabled = config.get_bool("features.context_budget").unwrap_or(false);
        out.fact_extraction_model_enabled = config
            .get_bool("features.fact_extraction_model")
            .unwrap_or(false);
        if let Some(v) = unsigned(config, "context_budget.threshold_tokens") {
            out.context_budget.threshold_tokens = v;
        }
        if let Some(v) = unsigned(config, "context_budget.hysteresis_tokens") {
            out.context_budget.hysteresis_tokens = v;
        }
        if let Some(v) = config.get_float("context_budget.prepare_ratio")
            && v.is_finite()
            && v > 0.0
            && v <= 1.0
        {
            out.context_budget.prepare_ratio = v;
        }
        out
    }

    /// Returns the effective host integration level; fallback policy can override this accessor.
    #[must_use]
    pub fn effective_host_level(&self, host: tkm_proto::Host) -> HostLevel {
        self.host(host).level
    }

    /// Integration mode the configuration resolves to, before doctor health. Disabled hosts and
    /// unsupported host and level combinations degrade to fold-only.
    #[must_use]
    pub fn configured_mode(&self, host: tkm_proto::Host) -> tkm_hosts::fold_only::IntegrationMode {
        use tkm_hosts::fold_only::{IntegrationMode, mode_for};
        let settings = self.host(host);
        let native = mode_for(host, true);
        match settings.level {
            _ if !settings.enabled => IntegrationMode::FoldOnly,
            HostLevel::Auto => native,
            HostLevel::Hooks if native == IntegrationMode::Hooks => native,
            HostLevel::Shim if native == IntegrationMode::Shim => native,
            _ => IntegrationMode::FoldOnly,
        }
    }

    /// Returns the settings for a host.
    #[must_use]
    pub fn host(&self, host: tkm_proto::Host) -> HostSettings {
        self.hosts.get(host.as_str()).copied().unwrap_or_default()
    }

    /// Returns whether the local pass-through proxy should be active for cache keep-alive.
    #[must_use]
    pub fn proxy_active(&self) -> bool {
        self.cache_keepalive_enabled
            && self.keepalive_hosts.iter().any(|name| {
                name.parse::<tkm_proto::Host>()
                    .is_ok_and(|host| self.host(host).enabled)
            })
    }

    /// Returns whether per-turn model routing is active for at least one enabled harness.
    #[must_use]
    pub fn routing_active(&self) -> bool {
        self.model_routing_enabled
            && self.routing.hosts.iter().any(|name| {
                name.parse::<tkm_proto::Host>()
                    .is_ok_and(|host| self.host(host).enabled)
            })
    }

    /// Returns whether the local pass-through proxy listener should be running.
    #[must_use]
    pub fn proxy_needed(&self) -> bool {
        self.proxy_active() || self.routing_active()
    }

    /// Loads the layered configuration for a repository root and maps it. A configuration that
    /// cannot be loaded yields the defaults plus one entry in [`Settings::config_errors`].
    pub fn load(paths: &Paths, repo_root: Option<&Path>, env: Vec<(String, String)>) -> Self {
        let inputs = LoadInputs {
            global_path: paths.global_config.clone(),
            repo_root: repo_root.map(Path::to_path_buf),
            env,
            flags: Vec::new(),
        };
        let mut settings = match load(&inputs) {
            Ok(config) => Self::from_config(&config),
            Err(error) => Self {
                config_errors: vec![error.to_string()],
                ..Self::default()
            },
        };
        let pricing_path = paths.config_dir.join("pricing.toml");
        match std::fs::read_to_string(&pricing_path) {
            Ok(text) => match tkm_core::ledger::PriceTable::parse(&text) {
                Ok(pricing) => settings.pricing = pricing,
                Err(error) => settings
                    .config_errors
                    .push(format!("{}: {error}", pricing_path.display())),
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => settings
                .config_errors
                .push(format!("{}: {error}", pricing_path.display())),
        }
        settings
    }
}

/// Supplies settings when a session starts.
pub trait SettingsSource: Send + Sync {
    /// Settings for a repository root (or none when the cwd is not in a checkout).
    fn settings_for(&self, repo_root: Option<&Path>) -> Arc<Settings>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct FileStamp {
    exists: bool,
    modified: Option<SystemTime>,
    len: u64,
}

impl FileStamp {
    fn read(path: &Path) -> Self {
        match std::fs::metadata(path) {
            Ok(meta) => Self {
                exists: true,
                modified: meta.modified().ok(),
                len: meta.len(),
            },
            Err(_) => Self {
                exists: false,
                modified: None,
                len: 0,
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ConfigStamp {
    global: FileStamp,
    repo: Option<FileStamp>,
    repo_local: Option<FileStamp>,
    pricing: FileStamp,
}

impl ConfigStamp {
    fn read(global_path: &Path, repo_root: Option<&Path>, pricing_path: &Path) -> Self {
        Self {
            global: FileStamp::read(global_path),
            repo: repo_root.map(|root| FileStamp::read(&root.join(".tokenimum.toml"))),
            repo_local: repo_root.map(|root| FileStamp::read(&root.join(".tokenimum.local.toml"))),
            pricing: FileStamp::read(pricing_path),
        }
    }
}

type SettingsCache = HashMap<Option<PathBuf>, (ConfigStamp, Arc<Settings>)>;

/// Reads the layered configuration files and the process environment, caching per-repo effective
/// settings by config file metadata so live edits take effect without restarting the daemon.
pub struct FileSettings {
    paths: Paths,
    env: Vec<(String, String)>,
    global_path: PathBuf,
    cache: Mutex<SettingsCache>,
}

impl FileSettings {
    /// Settings source over `paths` and a captured environment.
    pub fn new(paths: Paths, env: Vec<(String, String)>) -> Self {
        let global_path = env
            .iter()
            .rev()
            .find(|(k, _)| k == "TKM_CONFIG")
            .map_or_else(|| paths.global_config.clone(), |(_, v)| PathBuf::from(v));
        Self {
            paths,
            env,
            global_path,
            cache: Mutex::new(HashMap::new()),
        }
    }
}

impl SettingsSource for FileSettings {
    fn settings_for(&self, repo_root: Option<&Path>) -> Arc<Settings> {
        let pricing_path = self.paths.config_dir.join("pricing.toml");
        let stamp = ConfigStamp::read(&self.global_path, repo_root, &pricing_path);
        let key = repo_root.map(Path::to_path_buf);
        {
            let cache = self
                .cache
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some((cached_stamp, settings)) = cache.get(&key)
                && *cached_stamp == stamp
            {
                return Arc::clone(settings);
            }
        }
        let loaded = Arc::new(Settings::load(&self.paths, repo_root, self.env.clone()));
        let mut cache = self
            .cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        cache.insert(key, (stamp, Arc::clone(&loaded)));
        loaded
    }
}

/// Always returns the same settings (tests and benches).
pub struct FixedSettings(Arc<Settings>);

impl FixedSettings {
    /// Wraps fixed settings.
    pub fn new(settings: Settings) -> Self {
        Self(Arc::new(settings))
    }
}

impl SettingsSource for FixedSettings {
    fn settings_for(&self, _repo_root: Option<&Path>) -> Arc<Settings> {
        self.0.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_the_config_registry_defaults() {
        let dir = std::env::temp_dir().join("tkmd-settings-test-nonexistent");
        let paths = Paths::from_dirs(&dir, Some(&dir), Some(&dir), Some(&dir));
        let loaded = Settings::load(&paths, None, vec![]);
        let default = Settings::default();
        assert_eq!(loaded.loop_mode, default.loop_mode);
        assert_eq!(loaded.loop_cfg, default.loop_cfg);
        assert_eq!(loaded.inject, default.inject);
        assert!(
            loaded.config_errors.is_empty(),
            "{:?}",
            loaded.config_errors
        );
    }

    #[test]
    fn mechanism_switches_are_loaded_from_configuration() {
        let dir = std::env::temp_dir().join("tkmd-settings-switches-test-nonexistent");
        let paths = Paths::from_dirs(&dir, Some(&dir), Some(&dir), Some(&dir));
        let env = vec![
            ("TKM_FACTS_ENABLED".to_owned(), "false".to_owned()),
            ("TKM_LEDGER_ENABLED".to_owned(), "false".to_owned()),
        ];
        let settings = Settings::load(&paths, None, env);
        assert!(!settings.facts_enabled);
        assert!(!settings.ledger_enabled);
    }

    #[test]
    fn per_host_switches_and_levels_are_loaded() {
        let dir = std::env::temp_dir().join("tkmd-settings-hosts-test-nonexistent");
        let paths = Paths::from_dirs(&dir, Some(&dir), Some(&dir), Some(&dir));
        let settings = Settings::load(
            &paths,
            None,
            vec![
                ("TKM_HOSTS_CLAUDE_ENABLED".into(), "false".into()),
                ("TKM_HOSTS_CLAUDE_LEVEL".into(), "fold-only".into()),
                ("TKM_HOSTS_PI_LEVEL".into(), "shim".into()),
            ],
        );
        assert!(!settings.host(tkm_proto::Host::Claude).enabled);
        assert_eq!(
            settings.host(tkm_proto::Host::Claude).level,
            HostLevel::FoldOnly
        );
        assert_eq!(settings.host(tkm_proto::Host::Pi).level, HostLevel::Shim);
        assert_eq!(settings.host(tkm_proto::Host::Codex).level, HostLevel::Auto);
    }

    #[test]
    fn all_host_switches_and_levels_are_independent() {
        let dir = std::env::temp_dir().join("tkmd-settings-all-hosts-test-nonexistent");
        let paths = Paths::from_dirs(&dir, Some(&dir), Some(&dir), Some(&dir));
        let hosts = [
            tkm_proto::Host::Claude,
            tkm_proto::Host::Codex,
            tkm_proto::Host::Agy,
            tkm_proto::Host::Cursor,
            tkm_proto::Host::Kimi,
            tkm_proto::Host::Deepseek,
            tkm_proto::Host::Opencode,
            tkm_proto::Host::Pi,
        ];
        let levels = ["auto", "hooks", "shim", "fold-only"];
        for level in levels {
            let env = hosts
                .iter()
                .flat_map(|host| {
                    [
                        (
                            format!("TKM_HOSTS_{}_ENABLED", host.as_str().to_uppercase()),
                            "false".into(),
                        ),
                        (
                            format!("TKM_HOSTS_{}_LEVEL", host.as_str().to_uppercase()),
                            level.into(),
                        ),
                    ]
                })
                .collect();
            let settings = Settings::load(&paths, None, env);
            for host in hosts {
                assert!(!settings.host(host).enabled, "{}", host.as_str());
                let expected = match level {
                    "hooks" => HostLevel::Hooks,
                    "shim" => HostLevel::Shim,
                    "fold-only" => HostLevel::FoldOnly,
                    _ => HostLevel::Auto,
                };
                assert_eq!(settings.effective_host_level(host), expected);
            }
        }
    }

    #[test]
    fn agreement_defaults_off_and_can_be_enabled_by_configuration() {
        let dir = std::env::temp_dir().join("tkmd-agreement-settings-nonexistent");
        let paths = Paths::from_dirs(&dir, Some(&dir), Some(&dir), Some(&dir));
        assert!(!Settings::default().decide.agreement);
        let settings = Settings::load(
            &paths,
            None,
            vec![("TKM_DECIDE_AGREEMENT".into(), "true".into())],
        );
        assert!(settings.decide.agreement);
    }

    #[test]
    fn environment_overrides_loop_mode_and_decide_switch() {
        let dir = std::env::temp_dir().join("tkmd-settings-test-nonexistent");
        let paths = Paths::from_dirs(&dir, Some(&dir), Some(&dir), Some(&dir));
        let env = vec![
            ("TKM_LOOP_MODE".to_owned(), "shadow".to_owned()),
            ("TKM_DECIDE_ENABLED".to_owned(), "false".to_owned()),
            ("TKM_LOOP_GATE_MIN_TURNS".to_owned(), "9".to_owned()),
        ];
        let settings = Settings::load(&paths, None, env);
        assert_eq!(settings.loop_mode, LoopMode::Shadow);
        assert!(!settings.decide.enabled);
        assert_eq!(settings.loop_cfg.gate_min_turns, 9);
    }
}
