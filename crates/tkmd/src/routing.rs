//! Per-turn Anthropic model routing engine for the `tkmd` pass-through proxy (#42, ADR 0057).
//!
//! Only operates on Anthropic API-key logins (`LoginKind::ApiKey`) when both
//! `features.model_routing` and `routing.hosts` opt in. Never modifies anything other than
//! the JSON `model` field, and only when Clef classifies the redacted turn digest as
//! `routine` with confidence >= `routing.min_confidence` and the cache-aware cost model
//! predicts a positive net saving.

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::body::Bytes;
use axum::http::HeaderMap;
use serde_json::Value;
use sha2::{Digest, Sha256};
use tkm_core::ledger::PriceTable;
use tkm_core::model::Usage;
use tkm_decide::api::{Answer, Question};
use tkm_decide::cache::Purpose;
use tkm_decide::client::{DecideRequest, Outcome};
use tkm_decide::redact::{RedactContext, Redactor, is_dotenv_path};

use crate::daemon::Daemon;
use crate::settings::Settings;

/// Sticky routing confidence floor once a session is already on the cheap model.
const STICKY_MIN_CONFIDENCE: f64 = 0.65;
/// Conservative typical output token estimate for a routine turn.
const EST_ROUTINE_OUTPUT_TOKENS: u64 = 250;
/// Maximum digest length sent to Clef for routing classification.
const MAX_ROUTING_DIGEST_BYTES: usize = 4096;

/// Per-session routing state retained in memory.
#[derive(Debug, Default)]
pub struct SessionRouteState {
    /// Number of `/v1/messages` turns observed for this session.
    pub turn_count: u64,
    /// Model routed on the most recent turn.
    pub active_model: Option<String>,
    /// Timestamp of the last turn sent to the strong model.
    pub last_strong_at: Option<Instant>,
    /// Timestamp of the last turn sent to the cheap model.
    pub last_cheap_at: Option<Instant>,
    /// Cached per-turn decisions keyed by redacted digest hash.
    pub turn_cache: HashMap<String, CachedTurnDecision>,
}

/// Cached routing outcome for a specific turn digest.
#[derive(Debug, Clone)]
pub struct CachedTurnDecision {
    /// Whether Clef classified the turn as routine.
    pub is_routine: bool,
    /// Decision confidence in `[0.0, 1.0]`.
    pub confidence: f64,
}

/// Shared in-memory routing state across proxy requests.
#[derive(Debug, Default)]
pub struct RouterState {
    sessions: Mutex<HashMap<String, SessionRouteState>>,
}

impl RouterState {
    /// Create empty router state.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

/// Result of evaluating a `/v1/messages` request for model routing.
#[derive(Debug, Clone)]
pub struct RouteEvaluation {
    /// Original model from the request JSON.
    pub original_model: String,
    /// Model actually sent upstream (same as `original_model` unless downgraded).
    pub routed_model: String,
    /// Possibly rewritten request body (exact original `Bytes` if unchanged).
    pub body: Bytes,
    /// Decision label for the routing ledger.
    pub decision: String,
    /// Clef confidence, if Clef was queried.
    pub confidence: Option<f64>,
    /// Estimated per-turn saving in USD (including prompt-cache effects).
    pub estimated_saving_usd: f64,
    /// Whether this turn should be recorded in the routing ledger.
    pub should_record: bool,
}

/// Evaluate a `/v1/messages` request and optionally rewrite only the `model` field.
#[allow(clippy::too_many_arguments)]
pub async fn evaluate_request(
    daemon: &Arc<Daemon>,
    router: &RouterState,
    settings: &Settings,
    host: &str,
    session_key: &str,
    headers: &HeaderMap,
    raw_body: Bytes,
    ttl: Duration,
) -> RouteEvaluation {
    let Ok(mut json) = serde_json::from_slice::<Value>(&raw_body) else {
        return unchanged(raw_body, "unknown", "invalid_json", None, 0.0, false);
    };
    let Some(original_model) = json.get("model").and_then(Value::as_str).map(str::to_owned) else {
        return unchanged(raw_body, "unknown", "missing_model", None, 0.0, false);
    };

    if !settings.routing_active() || !settings.routing.hosts.iter().any(|h| h == host) {
        return unchanged(raw_body, &original_model, "disabled", None, 0.0, false);
    }

    let Some(pair) = settings
        .routing
        .pairs
        .iter()
        .find(|p| p.strong == original_model && p.host.as_deref().is_none_or(|h| h == host))
    else {
        return unchanged(raw_body, &original_model, "unknown_model", None, 0.0, true);
    };

    let (turn_count, already_on_cheap, last_strong_at, last_cheap_at) = {
        let guard = router
            .sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(s) = guard.get(session_key) {
            (
                s.turn_count,
                s.active_model.as_deref() == Some(pair.cheap.as_str()),
                s.last_strong_at,
                s.last_cheap_at,
            )
        } else {
            (0, false, None, None)
        }
    };

    if let Some(reason) =
        detect_always_strong(&json, headers, turn_count, &settings.routing.always_strong)
    {
        record_session_turn(router, session_key, &original_model, false);
        return unchanged(
            raw_body,
            &original_model,
            &format!("always_strong:{reason}"),
            None,
            0.0,
            true,
        );
    }

    let ttl_1h = ttl >= Duration::from_secs(3600);
    let (prefix_tokens, suffix_tokens, est_output_tokens) = estimate_turn_tokens(&json);
    let now = Instant::now();
    let strong_warm = last_strong_at.is_some_and(|t| now.saturating_duration_since(t) < ttl)
        || (!already_on_cheap && prefix_tokens > 0);
    let cheap_warm =
        already_on_cheap && last_cheap_at.is_some_and(|t| now.saturating_duration_since(t) < ttl);

    let Some(estimated_saving) = estimate_turn_saving(
        &settings.pricing,
        &pair.strong,
        &pair.cheap,
        prefix_tokens,
        suffix_tokens,
        est_output_tokens,
        ttl_1h,
        strong_warm,
        cheap_warm,
    ) else {
        record_session_turn(router, session_key, &original_model, false);
        return unchanged(raw_body, &original_model, "unpriced_model", None, 0.0, true);
    };

    if estimated_saving <= 0.0 {
        record_session_turn(router, session_key, &original_model, false);
        return unchanged(
            raw_body,
            &original_model,
            "cost_rejected",
            None,
            estimated_saving,
            true,
        );
    }

    let digest = build_routing_digest(&json);
    let digest_hash = short_hash(&digest);

    let cached = {
        let guard = router
            .sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard
            .get(session_key)
            .and_then(|s| s.turn_cache.get(&digest_hash).cloned())
    };

    let decision_result = if let Some(hit) = cached {
        Ok(hit)
    } else {
        query_clef(daemon, session_key, &digest, settings.routing.timeout_ms).await
    };

    let (is_routine, confidence) = match decision_result {
        Ok(res) => {
            let mut guard = router
                .sessions
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let entry = guard.entry(session_key.to_owned()).or_default();
            entry.turn_cache.insert(digest_hash, res.clone());
            (res.is_routine, res.confidence)
        }
        Err(err_kind) => {
            record_session_turn(router, session_key, &original_model, false);
            return unchanged(raw_body, &original_model, err_kind, None, 0.0, true);
        }
    };

    let required_conf = if already_on_cheap {
        STICKY_MIN_CONFIDENCE.min(settings.routing.min_confidence)
    } else {
        settings.routing.min_confidence
    };

    if !is_routine {
        record_session_turn(router, session_key, &original_model, false);
        return unchanged(
            raw_body,
            &original_model,
            "complex",
            Some(confidence),
            0.0,
            true,
        );
    }

    if confidence < required_conf {
        record_session_turn(router, session_key, &original_model, false);
        return unchanged(
            raw_body,
            &original_model,
            "low_confidence",
            Some(confidence),
            0.0,
            true,
        );
    }

    // Rewrite ONLY the `model` field.
    if let Some(obj) = json.as_object_mut() {
        obj.insert("model".to_owned(), Value::String(pair.cheap.clone()));
    }
    let Ok(rewritten_vec) = serde_json::to_vec(&json) else {
        record_session_turn(router, session_key, &original_model, false);
        return unchanged(
            raw_body,
            &original_model,
            "serialize_error",
            None,
            0.0,
            true,
        );
    };

    record_session_turn(router, session_key, &pair.cheap, true);
    RouteEvaluation {
        original_model,
        routed_model: pair.cheap.clone(),
        body: Bytes::from(rewritten_vec),
        decision: if already_on_cheap {
            "sticky_cheap".to_owned()
        } else {
            "downgraded".to_owned()
        },
        confidence: Some(confidence),
        estimated_saving_usd: estimated_saving,
        should_record: true,
    }
}

fn unchanged(
    body: Bytes,
    model: &str,
    decision: &str,
    confidence: Option<f64>,
    estimated_saving_usd: f64,
    should_record: bool,
) -> RouteEvaluation {
    RouteEvaluation {
        original_model: model.to_owned(),
        routed_model: model.to_owned(),
        body,
        decision: decision.to_owned(),
        confidence,
        estimated_saving_usd,
        should_record,
    }
}

fn record_session_turn(router: &RouterState, session_key: &str, model: &str, is_cheap: bool) {
    let mut guard = router
        .sessions
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let entry = guard.entry(session_key.to_owned()).or_default();
    entry.turn_count = entry.turn_count.saturating_add(1);
    entry.active_model = Some(model.to_owned());
    let now = Instant::now();
    if is_cheap {
        entry.last_cheap_at = Some(now);
    } else {
        entry.last_strong_at = Some(now);
    }
}

/// Detect whether the request matches any configured `always_strong` rule.
#[must_use]
pub fn detect_always_strong(
    json: &Value,
    headers: &HeaderMap,
    turn_count: u64,
    always_strong: &[String],
) -> Option<String> {
    let has_rule = |needle: &str| {
        always_strong
            .iter()
            .any(|item| item.eq_ignore_ascii_case(needle))
    };

    if has_rule("first_turn") && turn_count == 0 {
        return Some("first_turn".to_owned());
    }

    let system_text = extract_system_text(json).to_ascii_lowercase();
    if has_rule("plan_mode")
        && (system_text.contains("plan mode is active")
            || system_text.contains("you are in plan mode")
            || system_text.contains("enterplanmode")
            || system_text.contains("exitplanmode"))
    {
        return Some("plan_mode".to_owned());
    }

    let role_header = headers
        .get("x-superorchestrator-role")
        .or_else(|| headers.get("x-superorchestrator-profile"))
        .and_then(|v| v.to_str().ok())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();

    for rule in always_strong {
        let lower = rule.to_ascii_lowercase();
        if lower == "first_turn" || lower == "plan_mode" {
            continue;
        }
        if (!role_header.is_empty() && role_header.contains(&lower)) || system_text.contains(&lower)
        {
            return Some(rule.clone());
        }
    }

    None
}

fn extract_system_text(json: &Value) -> String {
    match json.get("system") {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(arr)) => arr
            .iter()
            .filter_map(|item| item.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

/// Build a redacted, bounded digest of the current turn for Clef classification.
///
/// Strips fenced code blocks, redacts secrets/env paths, and omits raw file contents.
#[must_use]
pub fn build_routing_digest(json: &Value) -> String {
    let redactor = Redactor::new(RedactContext {
        repo_root: PathBuf::new(),
        home: PathBuf::new(),
        env: Vec::new(),
    });
    let mut out = String::new();

    let messages = json
        .get("messages")
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice);

    let last_user_text = messages
        .iter()
        .rev()
        .find(|m| m.get("role").and_then(Value::as_str) == Some("user"))
        .map(extract_message_text)
        .unwrap_or_default();
    let cleaned_user = strip_code_blocks(&last_user_text);
    let redacted_user: String = redactor.redact(&cleaned_user).chars().take(500).collect();
    let _ = writeln!(out, "intent: {redacted_user}");

    let _ = writeln!(out, "recent_tools:");
    for msg in messages.iter().rev().take(6).rev() {
        if let Some(arr) = msg.get("content").and_then(Value::as_array) {
            for block in arr {
                match block.get("type").and_then(Value::as_str) {
                    Some("tool_use") => {
                        let name = block.get("name").and_then(Value::as_str).unwrap_or("tool");
                        let target = summarize_tool_input(block.get("input"), &redactor);
                        let _ = writeln!(out, "  use {name}: {target}");
                    }
                    Some("tool_result") => {
                        let is_err = block
                            .get("is_error")
                            .and_then(Value::as_bool)
                            .unwrap_or(false);
                        let _ = writeln!(out, "  result error={is_err}");
                    }
                    _ => {}
                }
            }
        }
    }
    let _ = writeln!(out, "messages: {}", messages.len());
    if out.len() > MAX_ROUTING_DIGEST_BYTES {
        let mut end = MAX_ROUTING_DIGEST_BYTES;
        while !out.is_char_boundary(end) {
            end -= 1;
        }
        out.truncate(end);
    }
    out
}

fn extract_message_text(msg: &Value) -> String {
    match msg.get("content") {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(arr)) => arr
            .iter()
            .filter_map(|b| {
                if b.get("type").and_then(Value::as_str) == Some("text") {
                    b.get("text").and_then(Value::as_str)
                } else {
                    None
                }
            })
            .collect::<Vec<_>>()
            .join(" "),
        _ => String::new(),
    }
}

fn strip_code_blocks(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_fence = false;
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            if !in_fence {
                out.push_str("[code] ");
            }
            in_fence = !in_fence;
            continue;
        }
        if !in_fence {
            out.push_str(line);
            out.push(' ');
        }
    }
    out
}

fn summarize_tool_input(input: Option<&Value>, redactor: &Redactor) -> String {
    let Some(obj) = input.and_then(Value::as_object) else {
        return String::new();
    };
    if let Some(path) = obj
        .get("file_path")
        .or_else(|| obj.get("path"))
        .and_then(Value::as_str)
    {
        if is_dotenv_path(Path::new(path)) {
            return "[dotenv]".to_owned();
        }
        return redactor.redact(path).chars().take(80).collect();
    }
    if let Some(cmd) = obj.get("command").and_then(Value::as_str) {
        return redactor.redact(cmd).chars().take(80).collect();
    }
    String::new()
}

/// Estimate `(prefix_tokens, suffix_tokens, est_output_tokens)` from an Anthropic request.
#[must_use]
pub fn estimate_turn_tokens(json: &Value) -> (u64, u64, u64) {
    let mut prefix_bytes = 0usize;
    let mut suffix_bytes = 0usize;

    let tools_has_cc = json.get("tools").is_some_and(has_cache_control);
    let system_has_cc = json.get("system").is_some_and(has_cache_control);

    let messages = json
        .get("messages")
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice);
    let last_msg_cc = messages.iter().rposition(has_cache_control);

    if let Some(tools) = json.get("tools") {
        let len = tools.to_string().len();
        if tools_has_cc || system_has_cc || last_msg_cc.is_some() {
            prefix_bytes = prefix_bytes.saturating_add(len);
        } else {
            suffix_bytes = suffix_bytes.saturating_add(len);
        }
    }
    if let Some(system) = json.get("system") {
        let len = system.to_string().len();
        if system_has_cc || last_msg_cc.is_some() {
            prefix_bytes = prefix_bytes.saturating_add(len);
        } else {
            suffix_bytes = suffix_bytes.saturating_add(len);
        }
    }

    for (idx, msg) in messages.iter().enumerate() {
        let len = msg.to_string().len();
        if last_msg_cc.is_some_and(|last| idx <= last) {
            prefix_bytes = prefix_bytes.saturating_add(len);
        } else {
            suffix_bytes = suffix_bytes.saturating_add(len);
        }
    }

    let max_tokens = json
        .get("max_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(EST_ROUTINE_OUTPUT_TOKENS);
    let est_output = max_tokens.min(EST_ROUTINE_OUTPUT_TOKENS);
    (
        u64::try_from(prefix_bytes / 4).unwrap_or(u64::MAX),
        u64::try_from(suffix_bytes / 4).unwrap_or(u64::MAX),
        est_output,
    )
}

fn has_cache_control(val: &Value) -> bool {
    match val {
        Value::Object(map) => {
            map.contains_key("cache_control") || map.values().any(has_cache_control)
        }
        Value::Array(arr) => arr.iter().any(has_cache_control),
        _ => false,
    }
}

/// Estimate per-turn USD saving (`cost(strong) - cost(cheap)`), accounting for per-model
/// prompt-cache writes vs reads. Returns `None` if either model lacks cache pricing.
#[must_use]
#[allow(clippy::too_many_arguments)]
pub fn estimate_turn_saving(
    pricing: &PriceTable,
    strong: &str,
    cheap: &str,
    prefix_tokens: u64,
    suffix_tokens: u64,
    est_output_tokens: u64,
    ttl_1h: bool,
    strong_warm: bool,
    cheap_warm: bool,
) -> Option<f64> {
    if !pricing.has_cache_price(strong) || !pricing.has_cache_price(cheap) {
        return None;
    }
    let strong_usage = Usage {
        input: suffix_tokens,
        output: est_output_tokens,
        cache_read: if strong_warm { prefix_tokens } else { 0 },
        cache_write: if strong_warm { 0 } else { prefix_tokens },
    };
    let cheap_usage = Usage {
        input: suffix_tokens,
        output: est_output_tokens,
        cache_read: if cheap_warm { prefix_tokens } else { 0 },
        cache_write: if cheap_warm { 0 } else { prefix_tokens },
    };

    let mut strong_cost = pricing.price_usage(strong, strong_usage)?;
    let mut cheap_cost = pricing.price_usage(cheap, cheap_usage)?;

    // For 1h TTL cache writes, Anthropic charges 2.0x base input vs 1.25x for 5m.
    // `price_usage` uses the model's 5m `cache_write` rate, so scale up if `ttl_1h`.
    if ttl_1h && prefix_tokens > 0 {
        if !strong_warm
            && let Some(extra) = pricing.cache_rewrite_saving(strong, prefix_tokens, true)
        {
            let five_m = pricing
                .cache_rewrite_saving(strong, prefix_tokens, false)
                .unwrap_or(0.0);
            strong_cost += (extra - five_m).max(0.0);
        }
        if !cheap_warm && let Some(extra) = pricing.cache_rewrite_saving(cheap, prefix_tokens, true)
        {
            let five_m = pricing
                .cache_rewrite_saving(cheap, prefix_tokens, false)
                .unwrap_or(0.0);
            cheap_cost += (extra - five_m).max(0.0);
        }
    }

    Some(strong_cost - cheap_cost)
}

async fn query_clef(
    daemon: &Arc<Daemon>,
    session_key: &str,
    digest: &str,
    timeout_ms: u64,
) -> Result<CachedTurnDecision, &'static str> {
    let mut criteria = BTreeMap::new();
    criteria.insert(
        "routine".to_owned(),
        "Simple, mechanical, or repetitive turn: running commands, formatting, reading files, or trivial edits.".to_owned(),
    );
    criteria.insert(
        "complex".to_owned(),
        "Planning, architecture, debugging subtle failures, code review, multi-file design, or uncertain work.".to_owned(),
    );
    let mut questions = BTreeMap::new();
    questions.insert(
        "complexity".to_owned(),
        Question::Choice {
            instructions: "Classify whether this coding assistant turn is routine or complex."
                .to_owned(),
            criteria,
        },
    );

    let req = DecideRequest {
        purpose: Purpose::ModelRouting,
        session_id: session_key.to_owned(),
        state: digest.to_owned(),
        questions,
    };

    let Ok(outcome) = tokio::time::timeout(
        Duration::from_millis(timeout_ms.max(1)),
        daemon.decider.decide(req),
    )
    .await
    else {
        return Err("timeout");
    };

    match outcome {
        Outcome::Decision(decision) => match decision.answers.get("complexity") {
            Some(Answer::Choice {
                choice,
                confidence,
                probabilities,
            }) => {
                let conf = confidence
                    .or_else(|| probabilities.as_ref().and_then(|p| p.get(choice).copied()))
                    .unwrap_or(0.0);
                Ok(CachedTurnDecision {
                    is_routine: choice == "routine",
                    confidence: conf,
                })
            }
            _ => Err("invalid_answer"),
        },
        Outcome::NoDecision(_) | Outcome::CodeOnly(_) => Err("decide_unavailable"),
    }
}

fn short_hash(text: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(text.as_bytes());
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(16);
    for byte in digest.iter().take(8) {
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

/// Incremental tracker for extracting token `Usage` from either JSON or SSE `/v1/messages` responses.
#[derive(Debug, Default)]
pub struct UsageTracker {
    is_sse: bool,
    buffer: Vec<u8>,
    usage: Usage,
    seen_any: bool,
}

impl UsageTracker {
    /// Create a tracker for the given response `Content-Type` header.
    #[must_use]
    pub fn new(content_type: Option<&str>) -> Self {
        let is_sse =
            content_type.is_some_and(|ct| ct.to_ascii_lowercase().contains("text/event-stream"));
        Self {
            is_sse,
            buffer: Vec::new(),
            usage: Usage::default(),
            seen_any: false,
        }
    }

    /// Feed a chunk of response bytes.
    pub fn push(&mut self, chunk: &[u8]) {
        if self.buffer.len().saturating_add(chunk.len()) <= 4 * 1024 * 1024 {
            self.buffer.extend_from_slice(chunk);
        }
        if self.is_sse {
            while let Some(pos) = self.buffer.iter().position(|&b| b == b'\n') {
                let line: Vec<u8> = self.buffer.drain(..=pos).collect();
                if let Ok(s) = std::str::from_utf8(&line)
                    && let Some(data) = s.trim().strip_prefix("data:")
                {
                    self.parse_sse_data(data.trim());
                }
            }
        }
    }

    fn parse_sse_data(&mut self, data: &str) {
        let Ok(val) = serde_json::from_str::<Value>(data) else {
            return;
        };
        if let Some(u) = val.pointer("/message/usage").or_else(|| val.get("usage")) {
            self.merge_usage(u);
        }
    }

    fn merge_usage(&mut self, u: &Value) {
        if let Some(v) = u.get("input_tokens").and_then(Value::as_u64) {
            self.usage.input = v;
            self.seen_any = true;
        }
        if let Some(v) = u.get("output_tokens").and_then(Value::as_u64) {
            self.usage.output = v;
            self.seen_any = true;
        }
        if let Some(v) = u.get("cache_read_input_tokens").and_then(Value::as_u64) {
            self.usage.cache_read = v;
            self.seen_any = true;
        }
        if let Some(v) = u.get("cache_creation_input_tokens").and_then(Value::as_u64) {
            self.usage.cache_write = v;
            self.seen_any = true;
        }
    }

    /// Finalize and compute realized USD cost using `pricing`.
    #[must_use]
    pub fn finish(mut self, pricing: &PriceTable, model: &str) -> Option<f64> {
        if !self.is_sse
            && let Ok(val) = serde_json::from_slice::<Value>(&self.buffer)
            && let Some(u) = val.get("usage")
        {
            self.merge_usage(u);
        }
        if !self.seen_any {
            return None;
        }
        pricing.price_usage(model, self.usage)
    }
}
