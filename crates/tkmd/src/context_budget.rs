//! Per-session context budget tracking, state-file snapshots, steering, and post-compaction
//! re-injection (#41).

use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tkm_core::facts::render;
use tkm_core::loopguard::shell_edits::shell_edit_paths;
use tkm_core::model::{HookEvent, RepoKey, Timestamp, Turn};
use tkm_decide::redact::{RedactContext, Redactor};
use tkm_hosts::SessionSource;
use tkm_hosts::fold_only::IntegrationMode;
use tkm_proto::Host;
use tkm_proto::monitor::MonitorMessage;
use tkm_store::{FactState, SessionKey};

use crate::daemon::{Daemon, lock};
use crate::fold::fact_from_record;
use crate::persist::EventInsert;
use crate::state::Tag;

const MAX_RECENT_PROMPTS: usize = 8;
const MAX_RECENT_DECISIONS: usize = 8;
const MAX_DECISION_CHARS: usize = 200;
const MAX_KEY_PATHS: usize = 32;
const MAX_FAILING_CALLS: usize = 8;
const MAX_CMD_CHARS: usize = 160;
const MAX_GOAL_INJECT_CHARS: usize = 800;
const MAX_POST_COMPACTION_CHARS: usize = 4000;
const MAX_ROLLOUT_ENRICH_BYTES: usize = 64 * 1024 * 1024;

/// Outcome of updating a session's context token counter against its budget threshold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BudgetTransition {
    /// No threshold boundary was crossed.
    None,
    /// Context crossed `threshold_tokens` while armed.
    Crossed,
    /// Context dropped below `threshold_tokens - hysteresis_tokens` while disarmed.
    Rearmed,
}

/// Per-session context budget state machine and lightweight context summary.
#[derive(Debug, Clone)]
pub struct ContextBudgetTracker {
    /// Whether crossing the threshold will fire a steering + state-file action.
    pub armed: bool,
    /// Latest measured context window tokens (`input + cache_read + cache_write`).
    pub current_context_tokens: u64,
    /// Number of threshold crossings observed in this session.
    pub crossings: u32,
    /// Number of compactions observed in this session.
    pub compaction_count: u32,
    /// Path to the latest Markdown state file written for this session.
    pub last_state_path: Option<PathBuf>,
    /// Recent user prompts (oldest first, capped).
    pub recent_prompts: Vec<String>,
    /// Recent decisions / redirects / judge notes (oldest first, capped).
    pub recent_decisions: Vec<String>,
    /// Repository-relative paths touched in this session (oldest first, capped).
    pub key_paths: Vec<String>,
    /// Unresolved failing tool commands (oldest first, capped).
    pub failing_calls: Vec<String>,
    /// Superorchestrator run ID when launched by superorchestrator.
    pub orchestrator_run_id: Option<String>,
}

impl Default for ContextBudgetTracker {
    fn default() -> Self {
        Self {
            armed: true,
            current_context_tokens: 0,
            crossings: 0,
            compaction_count: 0,
            last_state_path: None,
            recent_prompts: Vec::new(),
            recent_decisions: Vec::new(),
            key_paths: Vec::new(),
            failing_calls: Vec::new(),
            orchestrator_run_id: None,
        }
    }
}

impl ContextBudgetTracker {
    /// Updates the measured context token count and checks threshold / hysteresis transitions.
    pub fn update(
        &mut self,
        tokens: u64,
        threshold_tokens: u64,
        hysteresis_tokens: u64,
    ) -> BudgetTransition {
        self.current_context_tokens = tokens;
        if threshold_tokens == 0 {
            return BudgetTransition::None;
        }
        if self.armed && tokens >= threshold_tokens {
            self.armed = false;
            self.crossings = self.crossings.saturating_add(1);
            BudgetTransition::Crossed
        } else if !self.armed && tokens <= threshold_tokens.saturating_sub(hysteresis_tokens) {
            self.armed = true;
            BudgetTransition::Rearmed
        } else {
            BudgetTransition::None
        }
    }

    /// Records a compaction event and re-arms threshold detection.
    pub fn on_compacted(&mut self) {
        self.armed = true;
        self.compaction_count = self.compaction_count.saturating_add(1);
    }

    /// Records a user prompt for state-file summaries.
    pub fn record_prompt(&mut self, prompt: &str) {
        let trimmed = prompt.trim();
        if trimmed.is_empty() {
            return;
        }
        if self.recent_prompts.len() >= MAX_RECENT_PROMPTS {
            self.recent_prompts.remove(0);
        }
        self.recent_prompts
            .push(trimmed.chars().take(400).collect());
    }

    /// Records a decision or progress statement for state-file summaries.
    pub fn record_decision(&mut self, note: &str) {
        let collapsed = collapse_whitespace(note);
        if collapsed.is_empty() {
            return;
        }
        let truncated = truncate_smart(&collapsed, MAX_DECISION_CHARS);
        if self
            .recent_decisions
            .iter()
            .any(|existing| existing == &truncated)
        {
            return;
        }
        if self.recent_decisions.len() >= MAX_RECENT_DECISIONS {
            self.recent_decisions.remove(0);
        }
        self.recent_decisions.push(truncated);
    }

    /// Records a touched path from a tool call, keeping the most recent `MAX_KEY_PATHS`.
    pub fn record_path(&mut self, path: &Path) {
        let text = path.to_string_lossy();
        if text.is_empty() {
            return;
        }
        let owned = text.into_owned();
        if let Some(pos) = self.key_paths.iter().position(|p| p == &owned) {
            self.key_paths.remove(pos);
        } else if self.key_paths.len() >= MAX_KEY_PATHS {
            self.key_paths.remove(0);
        }
        self.key_paths.push(owned);
    }

    /// Records a failing command/call to surface in `open_tasks`.
    pub fn record_failing_call(&mut self, cmd: &str) {
        let normalized = truncate_smart(&collapse_whitespace(cmd), MAX_CMD_CHARS);
        if normalized.is_empty() {
            return;
        }
        if let Some(pos) = self.failing_calls.iter().position(|c| c == &normalized) {
            self.failing_calls.remove(pos);
        } else if self.failing_calls.len() >= MAX_FAILING_CALLS {
            self.failing_calls.remove(0);
        }
        self.failing_calls.push(normalized);
    }

    /// Clears a previously failing command/call when it later succeeds.
    pub fn clear_failing_call(&mut self, cmd: &str) {
        let normalized = truncate_smart(&collapse_whitespace(cmd), MAX_CMD_CHARS);
        if normalized.is_empty() {
            return;
        }
        self.failing_calls.retain(|c| c != &normalized);
    }
}

/// Structured state file written under `<data_dir>/context-state/` (JSON twin of the Markdown file).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextStateFile {
    /// Schema version (`1`).
    pub version: u32,
    /// Harness that owns the session.
    pub host: Host,
    /// Host-native session identifier.
    pub session_id: String,
    /// Normalized repository key.
    pub repo_key: String,
    /// Human-readable repository label.
    pub repo_label: String,
    /// Measured context tokens at the time of snapshot.
    pub context_tokens: u64,
    /// Configured threshold tokens.
    pub threshold_tokens: u64,
    /// Primary session goal (derived from initial/latest prompt).
    pub goal: String,
    /// Recorded decisions and redirects.
    pub decisions: Vec<String>,
    /// Open tasks / latest prompt / unresolved errors.
    pub open_tasks: Vec<String>,
    /// Key file paths touched in the session.
    pub key_paths: Vec<String>,
    /// Active verified repository facts.
    pub verified_facts: Vec<String>,
    /// Snapshot timestamp in Unix milliseconds.
    pub updated_at_ms: u64,
}

/// Returns `(md_path, json_path)` under `<data_dir>/context-state/` for a session.
#[must_use]
pub fn state_file_paths(data_dir: &Path, host: Host, session_id: &str) -> (PathBuf, PathBuf) {
    let sanitized: String = session_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .take(96)
        .collect();
    let stem = if sanitized.is_empty() {
        format!("{}-session", host.as_str())
    } else {
        format!("{}-{sanitized}", host.as_str())
    };
    let dir = data_dir.join("context-state");
    (
        dir.join(format!("{stem}.md")),
        dir.join(format!("{stem}.json")),
    )
}

/// Renders the Markdown state file with fixed headings.
#[must_use]
pub fn render_markdown(state: &ContextStateFile) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "# Session State\n");
    let _ = writeln!(out, "- Host: {}", state.host.as_str());
    let _ = writeln!(out, "- Session: {}", state.session_id);
    let _ = writeln!(out, "- Repository: {}", state.repo_label);
    let _ = writeln!(
        out,
        "- Context Tokens: {} / {}\n",
        state.context_tokens, state.threshold_tokens
    );

    let _ = writeln!(out, "## Goal");
    if state.goal.is_empty() {
        let _ = writeln!(out, "- (not recorded)\n");
    } else {
        let _ = writeln!(out, "{}\n", state.goal);
    }

    write_bullet_section(&mut out, "## Decisions", &state.decisions);
    write_bullet_section(&mut out, "## Open Tasks", &state.open_tasks);
    write_bullet_section(&mut out, "## Key Paths", &state.key_paths);
    write_bullet_section(&mut out, "## Verified Facts", &state.verified_facts);
    out
}

fn write_bullet_section(out: &mut String, heading: &str, items: &[String]) {
    let _ = writeln!(out, "{heading}");
    if items.is_empty() {
        let _ = writeln!(out, "- (none)\n");
    } else {
        for item in items {
            let _ = writeln!(out, "- {item}");
        }
        out.push('\n');
    }
}

/// Writes both the Markdown state file and its JSON twin.
///
/// # Errors
/// Returns an I/O error if creating the directory or writing either file fails.
pub fn write_state_files(
    md_path: &Path,
    json_path: &Path,
    state: &ContextStateFile,
) -> std::io::Result<()> {
    if let Some(parent) = md_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let md = render_markdown(state);
    let json = serde_json::to_string_pretty(state).map_err(std::io::Error::other)?;
    std::fs::write(md_path, md)?;
    std::fs::write(json_path, json)?;
    Ok(())
}

/// Returns whether `host` has a documented config-level auto-compaction threshold that
/// `tkmd`/`tkm` synchronizes (Codex `model_auto_compact_token_limit`).
#[must_use]
pub const fn host_has_native_auto_compact(host: Host) -> bool {
    matches!(host, Host::Codex)
}

/// Computes the effective steering threshold for `host`:
/// `round(threshold_tokens * prepare_ratio)` for hosts with native auto-compaction,
/// or `threshold_tokens` for hosts without.
#[must_use]
#[allow(clippy::cast_precision_loss, clippy::cast_sign_loss)]
pub fn effective_steering_threshold(host: Host, cfg: crate::settings::ContextBudgetConfig) -> u64 {
    if host_has_native_auto_compact(host) && cfg.threshold_tokens > 0 {
        ((cfg.threshold_tokens as f64) * cfg.prepare_ratio)
            .round()
            .max(1.0) as u64
    } else {
        cfg.threshold_tokens
    }
}

/// Returns whether `host` in `mode` has a proven live injection channel.
#[must_use]
pub const fn host_has_injection_channel(host: Host, mode: IntegrationMode) -> bool {
    if matches!(mode, IntegrationMode::FoldOnly) {
        return false;
    }
    !matches!(host, Host::Kimi)
}

/// Builds the steering message injected when context crosses the budget threshold.
#[must_use]
pub fn steering_message(
    host: Host,
    md_path: &Path,
    json_path: &Path,
    tokens: u64,
    threshold: u64,
    orchestrator_run_id: Option<&str>,
) -> String {
    if host_has_native_auto_compact(host) {
        return if let Some(run_id) = orchestrator_run_id {
            format!(
                "[tokenimum context budget] Compaction is imminent (context {tokens} tokens, auto-compact threshold {threshold}): \
update {} now (goal, decisions, open tasks, key paths, verified facts) (JSON twin: {}). \
Orchestrator run {run_id}: superorchestrator has no live restart-with-state API; \
to restart with a fresh context instead of compacting, finish this turn and have the parent \
call fork_agent or spawn_agent referencing {} in the prompt. Otherwise the host will auto-compact at {threshold} tokens.",
                md_path.display(),
                json_path.display(),
                md_path.display(),
            )
        } else {
            format!(
                "[tokenimum context budget] Compaction is imminent (context {tokens} tokens, auto-compact threshold {threshold}): \
update {} now (goal, decisions, open tasks, key paths, verified facts) (JSON twin: {}).",
                md_path.display(),
                json_path.display(),
            )
        };
    }

    let user_line = match host {
        Host::Cursor => format!(
            "Action for user: start a new chat or compact with {}.",
            md_path.display()
        ),
        Host::Pi => {
            "Action for user: run /compact (or compact via extension) to compact this session."
                .to_owned()
        }
        _ => "Action for user: run /compact to compact this session.".to_owned(),
    };

    if let Some(run_id) = orchestrator_run_id {
        format!(
            "[tokenimum context budget] Context is {tokens} tokens (threshold {threshold}). \
Update {} (and {}) with current goal, decisions, open tasks, and key paths. \
Orchestrator run {run_id}: superorchestrator has no live restart-with-state API; \
to restart with a fresh context instead of compacting, finish this turn and have the parent \
call fork_agent or spawn_agent referencing {} in the prompt. Otherwise fall back to compaction.\n{user_line}",
            md_path.display(),
            json_path.display(),
            md_path.display(),
        )
    } else {
        format!(
            "[tokenimum context budget] Context is {tokens} tokens (threshold {threshold}). \
Update {} (and {}) with current goal, decisions, open tasks, and key paths, then compact.\n{user_line}",
            md_path.display(),
            json_path.display(),
        )
    }
}

fn collapse_whitespace(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Truncates `text` to at most `max_chars` Unicode scalar values, preferring a word boundary
/// so words are not cut mid-word.
#[must_use]
pub fn truncate_smart(text: &str, max_chars: usize) -> String {
    let total = text.chars().count();
    if total <= max_chars {
        return text.to_owned();
    }
    if max_chars <= 3 {
        return text.chars().take(max_chars).collect();
    }
    let limit = max_chars - 3;
    let prefix: String = text.chars().take(limit).collect();
    let cut = prefix
        .char_indices()
        .rev()
        .find(|(_, c)| c.is_whitespace())
        .map(|(idx, _)| idx)
        .filter(|&idx| idx >= prefix.len() / 2);
    let body = match cut {
        Some(idx) => prefix[..idx].trim_end(),
        None => prefix.trim_end(),
    };
    format!("{body}...")
}

/// Builds the post-compaction re-injection message with the state file path and a short summary.
#[must_use]
pub fn post_compaction_message(md_path: &Path, state: Option<&ContextStateFile>) -> String {
    let mut out = format!(
        "[tokenimum context budget] Session compacted. Resume from state file: {}\nRead the state file for full details.",
        md_path.display()
    );
    if let Some(state) = state {
        if !state.goal.is_empty() {
            let goal = truncate_smart(&collapse_whitespace(&state.goal), MAX_GOAL_INJECT_CHARS);
            let _ = write!(out, "\nGoal: {goal}");
        }
        if !state.decisions.is_empty() {
            let _ = write!(out, "\nDecisions: {}", state.decisions.join("; "));
        }
        if !state.open_tasks.is_empty() {
            let _ = write!(out, "\nOpen tasks: {}", state.open_tasks.join("; "));
        }
        if !state.key_paths.is_empty() {
            let _ = write!(out, "\nKey paths: {}", state.key_paths.join(", "));
        }
    }
    truncate_smart(&out, MAX_POST_COMPACTION_CHARS)
}

/// Extracts the latest turn's context token count (`input + cache_read + cache_write`) from a
/// normalized session.
///
/// Uses the turn's last model call usage when tracked by the host reader, falling back to the
/// turn's aggregate usage for hosts that do not report per-call usage.
#[must_use]
pub fn latest_context_tokens(turns: &[Turn]) -> Option<u64> {
    turns
        .iter()
        .rev()
        .map(|turn| turn.last_call_usage.unwrap_or(turn.usage).context_tokens())
        .find(|tokens| *tokens > 0)
}

struct SnapshotInput {
    host: Host,
    session_id: String,
    key: SessionKey,
    repo: RepoKey,
    repo_label: String,
    root: PathBuf,
    cwd: PathBuf,
    agent_home: PathBuf,
    log_path: Option<PathBuf>,
    delegated: bool,
    tracker: ContextBudgetTracker,
}

impl Daemon {
    pub(crate) async fn run_measure_context(self: &Arc<Self>, tag: Tag) {
        let Some(input) = self.collect_snapshot_input(&tag) else {
            return;
        };
        let settings = self.live_settings_for(Some(&input.root));
        let tokens = if input.tracker.current_context_tokens > 0 {
            Some(input.tracker.current_context_tokens)
        } else {
            None
        };
        let log_tokens = self.read_latest_context_from_log(&input).await;
        let measured = log_tokens.or(tokens);
        let Some(tokens) = measured else {
            return;
        };

        let now = self.clock.now_ms();
        let threshold = settings.context_budget.threshold_tokens;
        let steer_threshold = effective_steering_threshold(input.host, settings.context_budget);
        let hysteresis = settings.context_budget.hysteresis_tokens;
        let enabled = settings.context_budget.enabled;

        let transition = {
            let mut guard = lock(&self.state);
            let Some(session) = guard.sessions.get_mut(&tag) else {
                return;
            };
            session.settings = settings.clone();
            let transition = if enabled {
                session
                    .context_budget
                    .update(tokens, steer_threshold, hysteresis)
            } else {
                session.context_budget.current_context_tokens = tokens;
                BudgetTransition::None
            };
            if self.monitor_tx.receiver_count() > 0 {
                let update = Self::session_update(session, "active");
                let _ = self.monitor_tx.send(MonitorMessage::Session(update));
            }
            transition
        };

        {
            let mut outbox = lock(&self.outbox);
            outbox
                .context_updates
                .push_back((input.key.clone(), tokens));
        }

        if transition != BudgetTransition::Crossed {
            self.flush_notify.notify_one();
            return;
        }

        let Some((md_path, json_path, _state_file)) = self
            .write_session_state(&input, tokens, threshold, now)
            .await
        else {
            return;
        };

        let mode = settings.configured_mode(input.host);
        let can_inject =
            host_has_injection_channel(input.host, mode) && !self.host_is_fold_only(input.host);
        let run_id = self
            .escalator
            .run_id(input.host, &input.session_id)
            .or_else(|| input.tracker.orchestrator_run_id.clone())
            .or_else(|| input.delegated.then(|| "delegated".to_owned()));

        {
            let mut guard = lock(&self.state);
            let mut outbox = lock(&self.outbox);
            if let Some(session) = guard.sessions.get_mut(&tag) {
                session.context_budget.last_state_path = Some(md_path.clone());
                if can_inject {
                    let msg = steering_message(
                        input.host,
                        &md_path,
                        &json_path,
                        tokens,
                        threshold,
                        run_id.as_deref(),
                    );
                    session.pending_inject = match session.pending_inject.take() {
                        Some(existing) => Some(format!("{existing}\n{msg}")),
                        None => Some(msg),
                    };
                }
            }
            let ts = Timestamp(i64::try_from(now).unwrap_or(i64::MAX));
            outbox.events.push_back(EventInsert {
                key: input.key.clone(),
                kind: "context_budget.crossed".into(),
                inputs: serde_json::json!({"context_tokens": tokens, "threshold_tokens": threshold}),
                template: "context_budget_crossed".into(),
                params: serde_json::json!({"context_tokens": tokens, "threshold_tokens": threshold, "state_path": md_path}),
                created_at: ts,
                evidence_ids: Vec::new(),
                decision_id: None,
            });
            outbox.events.push_back(state_written_event(
                input.key.clone(),
                &md_path,
                &json_path,
                ts,
            ));
            if !can_inject {
                outbox.events.push_back(EventInsert {
                    key: input.key.clone(),
                    kind: "context_budget.warning".into(),
                    inputs: serde_json::json!({"host": input.host.as_str(), "reason": "no_injection_channel"}),
                    template: "context_budget_warning".into(),
                    params: serde_json::json!({"state_path": md_path, "context_tokens": tokens}),
                    created_at: ts,
                    evidence_ids: Vec::new(),
                    decision_id: None,
                });
            }
        }
        self.flush_notify.notify_one();
    }

    fn collect_snapshot_input(&self, tag: &Tag) -> Option<SnapshotInput> {
        let guard = lock(&self.state);
        let session = guard.sessions.get(tag)?;
        Some(SnapshotInput {
            host: session.host,
            session_id: session.session_id.clone(),
            key: session.key.clone(),
            repo: session.repo.clone(),
            repo_label: session.repo_label.clone(),
            root: session.root.clone().unwrap_or_else(|| session.cwd.clone()),
            cwd: session.cwd.clone(),
            agent_home: session.agent_home.clone(),
            log_path: session.log_path.clone(),
            delegated: session.delegated,
            tracker: session.context_budget.clone(),
        })
    }

    async fn read_latest_context_from_log(&self, input: &SnapshotInput) -> Option<u64> {
        let path = input.log_path.clone().or_else(|| {
            crate::fold::derived_log_path(
                input.host,
                &input.agent_home,
                &input.cwd,
                &input.session_id,
            )
        })?;
        let adapter = self.adapters.get(input.host);
        let source = SessionSource {
            agent_home: input.agent_home.clone(),
            path,
            session_id: input.session_id.clone(),
            repo_key: input.repo.clone(),
            cwd: input.cwd.clone(),
        };
        tokio::task::spawn_blocking(move || adapter.read_session(&source).ok())
            .await
            .ok()
            .flatten()
            .and_then(|session| latest_context_tokens(&session.turns))
    }

    async fn build_state_file(
        &self,
        input: &SnapshotInput,
        tokens: u64,
        threshold: u64,
        now_ms: u64,
    ) -> ContextStateFile {
        let backing = self.backing.clone();
        let repo = input.repo.clone();
        let verified_facts = tokio::task::spawn_blocking(move || {
            backing
                .open()
                .and_then(|store| store.list_facts(&repo, Some(FactState::Active)))
                .unwrap_or_default()
                .into_iter()
                .filter_map(|record| fact_from_record(&record).map(|f| render::claim(&f.candidate)))
                .take(16)
                .collect::<Vec<_>>()
        })
        .await
        .unwrap_or_default();

        let redactor = Redactor::new(RedactContext {
            repo_root: input.root.clone(),
            home: self
                .env
                .iter()
                .rev()
                .find(|(k, _)| k == "HOME")
                .map(|(_, v)| PathBuf::from(v))
                .unwrap_or_default(),
            env: self.env.clone(),
        });

        let mut tracker = input.tracker.clone();
        if input.host == Host::Codex
            && let Some(rollout_path) = input.log_path.clone().or_else(|| {
                crate::fold::derived_log_path(
                    input.host,
                    &input.agent_home,
                    &input.cwd,
                    &input.session_id,
                )
            })
        {
            let cwd = input.cwd.clone();
            let adapter = self.adapters.get(input.host);
            let source = SessionSource {
                agent_home: input.agent_home.clone(),
                path: rollout_path.clone(),
                session_id: input.session_id.clone(),
                repo_key: input.repo.clone(),
                cwd: input.cwd.clone(),
            };
            let mut cloned = tracker.clone();
            let enriched = tokio::task::spawn_blocking(move || {
                if let Ok(session) = adapter.read_session(&source) {
                    for turn in &session.turns {
                        for call in &turn.calls {
                            for edit in &call.edits {
                                cloned.record_path(&edit.path);
                            }
                            if is_codex_shell_tool(&call.tool) {
                                for raw in shell_edit_paths(&call.args_digest) {
                                    if let Some(rel) = normalize_repo_path(&raw, Some(&cwd)) {
                                        cloned.record_path(&rel);
                                    }
                                }
                            }
                        }
                    }
                }
                enrich_codex_tracker_from_rollout(&rollout_path, &cwd, &mut cloned);
                cloned
            })
            .await;
            if let Ok(updated) = enriched {
                tracker = updated;
            }
        }

        let goal = tracker
            .recent_prompts
            .first()
            .map(|p| redactor.redact(p))
            .unwrap_or_default();
        let decisions = tracker
            .recent_decisions
            .iter()
            .map(|d| redactor.redact(d))
            .collect();
        let mut open_tasks: Vec<String> = tracker
            .recent_prompts
            .last()
            .filter(|_| tracker.recent_prompts.len() > 1)
            .map(|p| vec![redactor.redact(p)])
            .unwrap_or_default();
        for err in &tracker.failing_calls {
            open_tasks.push(format!("Resolve failing call: {}", redactor.redact(err)));
        }
        let key_paths = tracker
            .key_paths
            .iter()
            .map(|p| redactor.redact(p))
            .collect();
        let verified_facts = verified_facts
            .into_iter()
            .map(|f| redactor.redact(&f))
            .collect();

        ContextStateFile {
            version: 1,
            host: input.host,
            session_id: input.session_id.clone(),
            repo_key: input.repo.0.clone(),
            repo_label: redactor.redact(&input.repo_label),
            context_tokens: tokens,
            threshold_tokens: threshold,
            goal,
            decisions,
            open_tasks,
            key_paths,
            verified_facts,
            updated_at_ms: now_ms,
        }
    }

    async fn write_session_state(
        &self,
        input: &SnapshotInput,
        tokens: u64,
        threshold: u64,
        now_ms: u64,
    ) -> Option<(PathBuf, PathBuf, ContextStateFile)> {
        let state_file = self
            .build_state_file(input, tokens, threshold, now_ms)
            .await;
        let (md_path, json_path) =
            state_file_paths(&self.paths.data_dir, input.host, &input.session_id);
        let write_ok = tokio::task::spawn_blocking({
            let md = md_path.clone();
            let json = json_path.clone();
            let sf = state_file.clone();
            move || write_state_files(&md, &json, &sf)
        })
        .await
        .is_ok_and(|res| res.is_ok());
        if !write_ok {
            self.log_error(&format!(
                "context_budget: failed to write state file for {} {}",
                input.host.as_str(),
                input.session_id
            ));
            return None;
        }
        Some((md_path, json_path, state_file))
    }

    pub(crate) async fn handle_post_compaction(self: &Arc<Self>, tag: &Tag, event: &HookEvent) {
        if !event.is_compact {
            return;
        }
        let now = self.clock.now_ms();
        let (md_path, json_path) =
            state_file_paths(&self.paths.data_dir, event.host, &event.session_id);

        let (enabled, existing_path, threshold, tokens) = {
            let guard = lock(&self.state);
            let Some(session) = guard.sessions.get(tag) else {
                return;
            };
            (
                session.settings.context_budget.enabled,
                session.context_budget.last_state_path.clone(),
                session.settings.context_budget.threshold_tokens,
                session.context_budget.current_context_tokens,
            )
        };
        if !enabled {
            return;
        }

        let fresh_write = if let Some(input) = self.collect_snapshot_input(tag) {
            self.write_session_state(&input, tokens, threshold, now)
                .await
        } else {
            None
        };
        let (state_path, parsed_state, newly_written) =
            if let Some((written_md, written_json, sf)) = fresh_write {
                (
                    Some(written_md.clone()),
                    Some(sf),
                    Some((written_md, written_json)),
                )
            } else if existing_path.as_ref().is_some_and(|p| p.exists()) || md_path.exists() {
                let jp = json_path.clone();
                let parsed = tokio::task::spawn_blocking(move || {
                    std::fs::read_to_string(&jp)
                        .ok()
                        .and_then(|text| serde_json::from_str::<ContextStateFile>(&text).ok())
                })
                .await
                .ok()
                .flatten();
                (
                    Some(existing_path.unwrap_or_else(|| md_path.clone())),
                    parsed,
                    None,
                )
            } else {
                (None, None, None)
            };

        let ts = Timestamp(i64::try_from(now).unwrap_or(i64::MAX));
        let mut guard = lock(&self.state);
        let mut outbox = lock(&self.outbox);
        let Some(session) = guard.sessions.get_mut(tag) else {
            return;
        };
        if !session.settings.context_budget.enabled {
            return;
        }
        session.context_budget.on_compacted();
        if let Some((written_md, written_json)) = &newly_written {
            session.context_budget.last_state_path = Some(written_md.clone());
            outbox.events.push_back(state_written_event(
                session.key.clone(),
                written_md,
                written_json,
                ts,
            ));
        }
        if let Some(path) = state_path {
            let msg = post_compaction_message(&path, parsed_state.as_ref());
            session.pending_inject = match session.pending_inject.take() {
                Some(existing) => Some(format!("{existing}\n{msg}")),
                None => Some(msg),
            };
        }
        outbox.events.push_back(EventInsert {
            key: session.key.clone(),
            kind: "context_budget.compacted".into(),
            inputs: serde_json::json!({"compaction_count": session.context_budget.compaction_count}),
            template: "context_budget_compacted".into(),
            params: serde_json::json!({"state_path": md_path}),
            created_at: ts,
            evidence_ids: Vec::new(),
            decision_id: None,
        });
    }
}

fn state_written_event(
    key: SessionKey,
    md_path: &Path,
    json_path: &Path,
    created_at: Timestamp,
) -> EventInsert {
    EventInsert {
        key,
        kind: "context_budget.state_written".into(),
        inputs: serde_json::json!({"md_path": md_path, "json_path": json_path}),
        template: "context_budget_state_written".into(),
        params: serde_json::json!({"md_path": md_path, "json_path": json_path}),
        created_at,
        evidence_ids: Vec::new(),
        decision_id: None,
    }
}

pub(crate) fn is_codex_shell_tool(tool: &str) -> bool {
    matches!(
        tool,
        "Bash"
            | "bash"
            | "exec"
            | "exec_command"
            | "shell"
            | "shell_command"
            | "functions.exec"
            | "functions.exec_command"
    )
}

fn normalize_repo_path(raw: &str, cwd: Option<&Path>) -> Option<PathBuf> {
    let trimmed = raw.trim().trim_matches(|c| matches!(c, '"' | '\''));
    if trimmed.is_empty() {
        return None;
    }
    let path = Path::new(trimmed);
    let inner = match cwd.and_then(|root| path.strip_prefix(root).ok()) {
        Some(rest) => rest,
        None if path.is_absolute() => return None,
        None => path,
    };
    let mut clean = PathBuf::new();
    for component in inner.components() {
        match component {
            Component::Normal(part) => clean.push(part),
            Component::CurDir => {}
            _ => return None,
        }
    }
    (!clean.as_os_str().is_empty()).then_some(clean)
}

fn extract_patch_file_paths(text: &str, cwd: Option<&Path>, out: &mut Vec<String>) {
    const MARKERS: [&str; 4] = [
        "*** Add File: ",
        "*** Update File: ",
        "*** Delete File: ",
        "*** Move to: ",
    ];
    for line in text.lines() {
        let trimmed = line.trim_start();
        for marker in MARKERS {
            if let Some(raw_path) = trimmed.strip_prefix(marker)
                && let Some(rel) = normalize_repo_path(raw_path, cwd)
            {
                let s = rel.to_string_lossy().into_owned();
                if !out.iter().any(|existing| existing == &s) {
                    out.push(s);
                }
            }
        }
    }
}

fn read_js_string_literal(rest: &str) -> Option<(String, usize)> {
    let mut chars = rest.char_indices();
    let (_, quote) = chars.next()?;
    if !matches!(quote, '"' | '\'' | '`') {
        return None;
    }
    let mut out = String::new();
    let mut escaped = false;
    for (idx, ch) in chars {
        if escaped {
            match ch {
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                '\\' => out.push('\\'),
                '"' => out.push('"'),
                '\'' => out.push('\''),
                '`' => out.push('`'),
                other => {
                    out.push('\\');
                    out.push(other);
                }
            }
            escaped = false;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            continue;
        }
        if ch == quote {
            return Some((out, idx + ch.len_utf8()));
        }
        out.push(ch);
    }
    None
}

fn extract_exec_wrapper_inputs(script: &str) -> (Vec<String>, Vec<String>) {
    let mut patches = Vec::new();
    let mut commands = Vec::new();

    let mut search = script;
    while let Some(pos) = search.find("tools.apply_patch(") {
        let after = &search[pos + "tools.apply_patch(".len()..];
        let trimmed = after.trim_start();
        if let Some((lit, consumed)) = read_js_string_literal(trimmed) {
            patches.push(lit);
            search = &trimmed[consumed..];
        } else {
            search = after;
        }
    }

    let mut search = script;
    while let Some(pos) = search.find("exec_command(") {
        let after = &search[pos + "exec_command(".len()..];
        if let Some(cmd_pos) = after.find("cmd:") {
            let val = after[cmd_pos + "cmd:".len()..].trim_start();
            if let Some((lit, consumed)) = read_js_string_literal(val) {
                commands.push(lit);
                search = &val[consumed..];
                continue;
            }
        }
        search = after;
    }

    (patches, commands)
}

/// Pure extractor for repository-relative file paths edited by a Codex tool call.
///
/// Handles `apply_patch` inputs (`*** Update File:`, `*** Add File:`, `*** Delete File:`,
/// `*** Move to:`) as well as `Bash` / `exec` / `exec_command` shell commands that clearly edit
/// files (`apply_patch` heredocs, `sed -i`, `> file` redirects, `tee`, and `tools.apply_patch` /
/// `tools.exec_command` wrappers).
#[must_use]
pub fn extract_codex_edited_paths(
    tool_name: &str,
    tool_input: &Value,
    cwd: Option<&Path>,
) -> Vec<String> {
    let mut out = Vec::new();
    if tool_name == "apply_patch" {
        if let Some(text) = tool_input
            .as_str()
            .or_else(|| tool_input.get("command").and_then(Value::as_str))
            .or_else(|| tool_input.get("patch").and_then(Value::as_str))
            .or_else(|| tool_input.get("input").and_then(Value::as_str))
        {
            extract_patch_file_paths(text, cwd, &mut out);
        }
        return out;
    }

    if is_codex_shell_tool(tool_name)
        && let Some(raw) = tool_input
            .as_str()
            .or_else(|| tool_input.get("command").and_then(Value::as_str))
            .or_else(|| tool_input.get("cmd").and_then(Value::as_str))
            .or_else(|| tool_input.get("input").and_then(Value::as_str))
    {
        let (patches, commands) = extract_exec_wrapper_inputs(raw);
        if patches.is_empty() && commands.is_empty() {
            extract_patch_file_paths(raw, cwd, &mut out);
            for path in shell_edit_paths(raw) {
                if let Some(rel) = normalize_repo_path(&path, cwd) {
                    let s = rel.to_string_lossy().into_owned();
                    if !out.iter().any(|existing| existing == &s) {
                        out.push(s);
                    }
                }
            }
        } else {
            for patch in patches {
                extract_patch_file_paths(&patch, cwd, &mut out);
            }
            for cmd in commands {
                extract_patch_file_paths(&cmd, cwd, &mut out);
                for path in shell_edit_paths(&cmd) {
                    if let Some(rel) = normalize_repo_path(&path, cwd) {
                        let s = rel.to_string_lossy().into_owned();
                        if !out.iter().any(|existing| existing == &s) {
                            out.push(s);
                        }
                    }
                }
            }
        }
    }
    out
}

/// Extracts edited paths from a Codex `PostToolUse` hook payload.
#[must_use]
pub fn extract_codex_edited_paths_from_payload(payload: &Value, cwd: Option<&Path>) -> Vec<String> {
    let Some(tool_name) = payload.get("tool_name").and_then(Value::as_str) else {
        return Vec::new();
    };
    let tool_input = payload.get("tool_input").unwrap_or(&Value::Null);
    extract_codex_edited_paths(tool_name, tool_input, cwd)
}

fn is_codex_exec_tool(tool: &str) -> bool {
    matches!(tool, "exec" | "functions.exec")
}

fn collect_exit_codes_from_text(text: &str, out: &mut Vec<i32>) {
    let mut idx = 0;
    while let Some(rel) = text[idx..].find('{') {
        let start = idx + rel;
        let mut stream = serde_json::Deserializer::from_str(&text[start..]).into_iter::<Value>();
        if let Some(Ok(value)) = stream.next() {
            if let Value::Object(obj) = value
                && let Some(code) = obj
                    .get("exit_code")
                    .and_then(Value::as_i64)
                    .and_then(|c| i32::try_from(c).ok())
            {
                out.push(code);
            }
            idx = start + stream.byte_offset().max(1);
        } else {
            idx = start + 1;
        }
    }
}

fn collect_exit_codes_from_value(value: &Value, out: &mut Vec<i32>) {
    match value {
        Value::String(text) => {
            let trimmed = text.trim();
            if trimmed.starts_with('[')
                && let Ok(parsed @ Value::Array(_)) = serde_json::from_str::<Value>(trimmed)
            {
                collect_exit_codes_from_value(&parsed, out);
                return;
            }
            collect_exit_codes_from_text(text, out);
        }
        Value::Array(items) => {
            for item in items {
                collect_exit_codes_from_value(item, out);
            }
        }
        Value::Object(obj) => {
            if let Some(code) = obj
                .get("exit_code")
                .and_then(Value::as_i64)
                .and_then(|c| i32::try_from(c).ok())
            {
                out.push(code);
            } else if let Some(text) = obj.get("text").and_then(Value::as_str) {
                collect_exit_codes_from_text(text, out);
            } else {
                let before = out.len();
                if let Some(inner) = obj.get("content").or_else(|| obj.get("output")) {
                    collect_exit_codes_from_value(inner, out);
                }
                if out.len() == before
                    && let Some(meta) = obj.get("metadata")
                {
                    collect_exit_codes_from_value(meta, out);
                }
            }
        }
        _ => {}
    }
}

/// Extracts `(cmd, exit_code)` pairs from a Codex `exec` JS orchestration tool call.
///
/// Parses nested `exec_command` JSON result objects in `tool_response` (handling both string
/// and `input_text` array forms) and pairs each `exit_code` by order with `cmd` strings
/// extracted from `tool_input`. Falls back to the full input text when counts differ.
#[must_use]
pub fn extract_codex_exec_outcomes(
    tool_name: &str,
    tool_input: &Value,
    tool_response: &Value,
) -> Vec<(String, i32)> {
    if !is_codex_exec_tool(tool_name) {
        return Vec::new();
    }
    let Some(raw_input) = tool_input
        .as_str()
        .or_else(|| tool_input.get("command").and_then(Value::as_str))
        .or_else(|| tool_input.get("cmd").and_then(Value::as_str))
        .or_else(|| tool_input.get("input").and_then(Value::as_str))
        .or_else(|| tool_input.get("code").and_then(Value::as_str))
    else {
        return Vec::new();
    };

    let mut exit_codes = Vec::new();
    collect_exit_codes_from_value(tool_response, &mut exit_codes);
    if exit_codes.is_empty() {
        return Vec::new();
    }

    let (_, commands) = extract_exec_wrapper_inputs(raw_input);
    if commands.len() == exit_codes.len() {
        commands.into_iter().zip(exit_codes).collect()
    } else {
        exit_codes
            .into_iter()
            .map(|code| (raw_input.to_owned(), code))
            .collect()
    }
}

/// Extracts `(cmd, exit_code)` pairs from a Codex `PostToolUse` hook payload for `exec` calls.
#[must_use]
pub fn extract_codex_exec_outcomes_from_payload(payload: &Value) -> Vec<(String, i32)> {
    let Some(tool_name) = payload.get("tool_name").and_then(Value::as_str) else {
        return Vec::new();
    };
    let tool_input = payload.get("tool_input").unwrap_or(&Value::Null);
    let tool_response = payload.get("tool_response").unwrap_or(&Value::Null);
    extract_codex_exec_outcomes(tool_name, tool_input, tool_response)
}

fn extract_text_parts(content: Option<&Value>) -> String {
    let Some(parts) = content.and_then(Value::as_array) else {
        return String::new();
    };
    let mut out = String::new();
    for part in parts {
        let kind = part.get("type").and_then(Value::as_str);
        if matches!(kind, Some("Text" | "text" | "output_text"))
            && let Some(text) = part.get("text").and_then(Value::as_str)
        {
            if !out.is_empty() && !out.ends_with('\n') {
                out.push(' ');
            }
            out.push_str(text);
        }
    }
    out
}

fn first_command_line(cmd: &str) -> &str {
    cmd.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("")
}

fn parse_rollout_call_input(raw: &Value) -> Value {
    if let Value::String(text) = raw {
        let trimmed = text.trim();
        if trimmed.starts_with('{')
            && let Ok(parsed @ Value::Object(_)) = serde_json::from_str::<Value>(trimmed)
        {
            return parsed;
        }
    }
    raw.clone()
}

fn extract_shell_command_text(input: &Value) -> Option<String> {
    if let Some(s) = input.as_str() {
        return Some(s.to_owned());
    }
    let obj = input.as_object()?;
    for key in ["cmd", "command", "input", "code"] {
        if let Some(val) = obj.get(key) {
            if let Some(s) = val.as_str() {
                return Some(s.to_owned());
            }
            if let Some(arr) = val.as_array() {
                let parts: Vec<&str> = arr.iter().filter_map(Value::as_str).collect();
                if !parts.is_empty() {
                    if parts.len() >= 3 && matches!(parts[1], "-c" | "-lc" | "-ic") {
                        return Some(parts[2..].join(" "));
                    }
                    return Some(parts.join(" "));
                }
            }
        }
    }
    None
}

fn apply_rollout_call_outcomes(
    name: &str,
    input: &Value,
    output: &Value,
    tracker: &mut ContextBudgetTracker,
) {
    if is_codex_exec_tool(name) {
        for (cmd, exit_code) in extract_codex_exec_outcomes(name, input, output) {
            let line = first_command_line(&cmd);
            if exit_code != 0 {
                tracker.record_failing_call(line);
            } else {
                tracker.clear_failing_call(line);
            }
        }
        return;
    }

    if is_codex_shell_tool(name)
        && let Some(cmd) = extract_shell_command_text(input)
    {
        let mut exit_codes = Vec::new();
        collect_exit_codes_from_value(output, &mut exit_codes);
        let line = first_command_line(&cmd);
        for exit_code in exit_codes {
            if exit_code != 0 {
                tracker.record_failing_call(line);
            } else {
                tracker.clear_failing_call(line);
            }
        }
    }
}

/// Enriches a [`ContextBudgetTracker`] from a Codex rollout `.jsonl` or `.jsonl.zst` file
/// for events hooks may have missed (`custom_tool_call` / `function_call` inputs & outcomes,
/// `AgentMessage` / assistant `message` commentary, and `UserMessage` if no prompt was recorded).
pub fn enrich_codex_tracker_from_rollout(
    path: &Path,
    cwd: &Path,
    tracker: &mut ContextBudgetTracker,
) {
    use std::io::Read as _;
    let Ok(file) = std::fs::File::open(path) else {
        return;
    };
    let cap = u64::try_from(MAX_ROLLOUT_ENRICH_BYTES).unwrap_or(u64::MAX);
    let mut raw = Vec::new();
    if file
        .take(cap.saturating_add(1))
        .read_to_end(&mut raw)
        .is_err()
        || raw.len() > MAX_ROLLOUT_ENRICH_BYTES
    {
        return;
    }
    let bytes = if path.extension().is_some_and(|ext| ext == "zst") {
        let Ok(decompressed) =
            tkm_hosts::codex::reader::decompress_zstd(&raw, MAX_ROLLOUT_ENRICH_BYTES)
        else {
            return;
        };
        decompressed
    } else {
        raw
    };

    let mut pending_calls: HashMap<String, (String, Value)> = HashMap::new();

    for line in bytes.split(|b| *b == b'\n') {
        let line = line.trim_ascii();
        if line.is_empty() {
            continue;
        }
        let Ok(Value::Object(record)) = serde_json::from_slice::<Value>(line) else {
            continue;
        };
        let Some(payload) = record.get("payload").and_then(Value::as_object) else {
            continue;
        };
        match record.get("type").and_then(Value::as_str) {
            Some("event_msg") => match payload.get("type").and_then(Value::as_str) {
                Some("item_completed") => {
                    let Some(item) = payload.get("item").and_then(Value::as_object) else {
                        continue;
                    };
                    match item.get("type").and_then(Value::as_str) {
                        Some("AgentMessage") => {
                            let text = extract_text_parts(item.get("content"));
                            tracker.record_decision(&text);
                        }
                        Some("UserMessage") if tracker.recent_prompts.is_empty() => {
                            let text = extract_text_parts(item.get("content"));
                            tracker.record_prompt(&text);
                        }
                        _ => {}
                    }
                }
                Some("agent_message") => {
                    if let Some(msg) = payload.get("message").and_then(Value::as_str) {
                        tracker.record_decision(msg);
                    }
                }
                _ => {}
            },
            Some("response_item") => match payload.get("type").and_then(Value::as_str) {
                Some("custom_tool_call") => {
                    if let Some(name) = payload.get("name").and_then(Value::as_str)
                        && let Some(input) = payload.get("input")
                    {
                        for p in extract_codex_edited_paths(name, input, Some(cwd)) {
                            tracker.record_path(Path::new(&p));
                        }
                        if (is_codex_exec_tool(name) || is_codex_shell_tool(name))
                            && let Some(call_id) = payload.get("call_id").and_then(Value::as_str)
                        {
                            pending_calls
                                .insert(call_id.to_owned(), (name.to_owned(), input.clone()));
                        }
                    }
                }
                Some("function_call") => {
                    if let Some(name) = payload.get("name").and_then(Value::as_str)
                        && let Some(raw_args) =
                            payload.get("arguments").or_else(|| payload.get("input"))
                    {
                        let parsed = parse_rollout_call_input(raw_args);
                        for p in extract_codex_edited_paths(name, &parsed, Some(cwd)) {
                            tracker.record_path(Path::new(&p));
                        }
                        if (is_codex_exec_tool(name) || is_codex_shell_tool(name))
                            && let Some(call_id) = payload.get("call_id").and_then(Value::as_str)
                        {
                            pending_calls.insert(call_id.to_owned(), (name.to_owned(), parsed));
                        }
                    }
                }
                Some("custom_tool_call_output" | "function_call_output") => {
                    if let Some(call_id) = payload.get("call_id").and_then(Value::as_str)
                        && let Some((name, input)) = pending_calls.remove(call_id)
                    {
                        let output = payload.get("output").unwrap_or(&Value::Null);
                        apply_rollout_call_outcomes(&name, &input, output, tracker);
                    }
                }
                Some("message")
                    if payload.get("role").and_then(Value::as_str) == Some("assistant") =>
                {
                    let text = extract_text_parts(payload.get("content"));
                    tracker.record_decision(&text);
                }
                _ => {}
            },
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    use serde_json::json;

    #[test]
    fn codex_extract_edited_paths_from_apply_patch_and_exec_shell() {
        let cwd = Path::new("/work/repo");
        let patch = json!({
            "command": "*** Begin Patch\n*** Update File: src/lib.rs\n@@\n-a\n+b\n*** Add File: /work/repo/src/new.rs\n+x\n*** Delete File: old.txt\n*** Add File: /etc/passwd\n+no\n*** Update File: ../escape.rs\n*** End Patch\n"
        });
        assert_eq!(
            extract_codex_edited_paths("apply_patch", &patch, Some(cwd)),
            vec!["src/lib.rs", "src/new.rs", "old.txt"]
        );

        let heredoc = json!({
            "command": "apply_patch <<'PATCH'\n*** Begin Patch\n*** Update File: crates/app/src/main.rs\n*** End Patch\nPATCH"
        });
        assert_eq!(
            extract_codex_edited_paths("Bash", &heredoc, Some(cwd)),
            vec!["crates/app/src/main.rs"]
        );

        let sed_cmd = json!({"command": "sed -i 's/foo/bar/' src/config.rs"});
        assert_eq!(
            extract_codex_edited_paths("exec_command", &sed_cmd, Some(cwd)),
            vec!["src/config.rs"]
        );

        let redirect =
            json!({"command": "echo hi > docs/notes.txt && cargo test > /tmp/out.log 2>/dev/null"});
        assert_eq!(
            extract_codex_edited_paths("Bash", &redirect, Some(cwd)),
            vec!["docs/notes.txt"]
        );

        let wrapper = Value::String(
            "text(await tools.apply_patch(\"*** Begin Patch\\n*** Update File: /work/repo/a.rs\\n*** End Patch\"));\ntext(await tools.exec_command({cmd:\"sed -i 's/1/2/' b.rs\",max_output_tokens:1000}));\n"
                .to_owned(),
        );
        assert_eq!(
            extract_codex_edited_paths("exec", &wrapper, Some(cwd)),
            vec!["a.rs", "b.rs"]
        );

        let readonly = json!({"command": "cargo test --workspace"});
        assert_eq!(
            extract_codex_edited_paths("Bash", &readonly, Some(cwd)),
            Vec::<String>::new()
        );
    }

    #[test]
    fn post_compaction_message_caps_length_and_truncates_goal_smartly() {
        let long_goal = "implement ".repeat(120) + "superlongfinalword";
        let state = ContextStateFile {
            version: 1,
            host: Host::Codex,
            session_id: "s1".into(),
            repo_key: "repo".into(),
            repo_label: "repo".into(),
            context_tokens: 40_000,
            threshold_tokens: 35_000,
            goal: long_goal,
            decisions: (0..8)
                .map(|i| format!("Decision {i}: {}", "details ".repeat(40)))
                .collect(),
            open_tasks: vec!["Resolve failing call: cargo test".into()],
            key_paths: (0..32)
                .map(|i| format!("src/module_{i}/file_{i}.rs"))
                .collect(),
            verified_facts: Vec::new(),
            updated_at_ms: 0,
        };
        let msg = post_compaction_message(Path::new("/tmp/state.md"), Some(&state));
        assert!(
            msg.chars().count() <= MAX_POST_COMPACTION_CHARS,
            "message exceeded cap: {} chars",
            msg.chars().count()
        );
        assert!(
            msg.contains("Read the state file for full details."),
            "{msg}"
        );
        assert!(msg.contains("Goal: "), "{msg}");
        assert!(msg.contains("Decisions: "), "{msg}");
        // Goal was smartly truncated on a word boundary before superlongfinalword.
        let goal_line = msg.lines().find(|l| l.starts_with("Goal: ")).unwrap();
        assert!(goal_line.ends_with("..."), "{goal_line}");
        assert!(!goal_line.ends_with("implem..."), "{goal_line}");
    }

    #[test]
    fn tracker_failing_call_cleared_on_success_and_key_paths_keep_most_recent() {
        let mut tracker = ContextBudgetTracker::default();
        tracker.record_failing_call("cargo test");
        assert_eq!(tracker.failing_calls, vec!["cargo test"]);
        tracker.clear_failing_call("cargo test");
        assert_eq!(tracker.failing_calls, Vec::<String>::new());

        for i in 0..(MAX_KEY_PATHS + 5) {
            tracker.record_path(Path::new(&format!("src/f{i}.rs")));
        }
        assert_eq!(tracker.key_paths.len(), MAX_KEY_PATHS);
        assert!(!tracker.key_paths.contains(&"src/f0.rs".to_owned()));
        assert!(
            tracker
                .key_paths
                .contains(&format!("src/f{}.rs", MAX_KEY_PATHS + 4))
        );
    }

    #[test]
    fn codex_exec_nested_failing_call_from_array_and_string_responses() {
        let input = Value::String(
            "text(await tools.exec_command({cmd:\"pytest -q tests/test_downstream_regressions.py\"}))"
                .to_owned(),
        );
        let array_response = json!([
            {
                "type": "input_text",
                "text": "Script completed\nWall time 0.7 seconds\nOutput:\n"
            },
            {
                "type": "input_text",
                "text": "{\"chunk_id\":\"fef0f0\",\"wall_time_seconds\":0.50,\"exit_code\":1,\"original_token_count\":1693,\"output\":\"FFFFFFFFFFFF   [100%]\\n=== FAILURES ===...\"}"
            }
        ]);
        let outcomes = extract_codex_exec_outcomes("exec", &input, &array_response);
        assert_eq!(
            outcomes,
            vec![(
                "pytest -q tests/test_downstream_regressions.py".to_owned(),
                1
            )]
        );

        let string_response = Value::String(array_response.to_string());
        assert_eq!(
            extract_codex_exec_outcomes("exec", &input, &string_response),
            outcomes
        );

        let mut tracker = ContextBudgetTracker::default();
        for (cmd, code) in outcomes {
            if code != 0 {
                tracker.record_failing_call(&cmd);
            } else {
                tracker.clear_failing_call(&cmd);
            }
        }
        assert_eq!(
            tracker.failing_calls,
            vec!["pytest -q tests/test_downstream_regressions.py"]
        );
    }

    #[test]
    fn codex_exec_later_zero_exit_clears_failing_call() {
        let input = json!(
            "text(await tools.exec_command({cmd:\"pytest -q tests/test_downstream_regressions.py\"}))"
        );
        let fail_resp = json!([
            {"type": "input_text", "text": "Script completed\nWall time 0.7 seconds\nOutput:\n"},
            {"type": "input_text", "text": "{\"chunk_id\":\"fef0f0\",\"exit_code\":1,\"output\":\"fail\"}"}
        ]);
        let pass_resp = json!([
            {"type": "input_text", "text": "Script completed\nWall time 0.3 seconds\nOutput:\n"},
            {"type": "input_text", "text": "{\"chunk_id\":\"fef0f1\",\"exit_code\":0,\"output\":\"ok\"}"}
        ]);

        let mut tracker = ContextBudgetTracker::default();
        for (cmd, code) in extract_codex_exec_outcomes("exec", &input, &fail_resp) {
            if code != 0 {
                tracker.record_failing_call(&cmd);
            } else {
                tracker.clear_failing_call(&cmd);
            }
        }
        assert_eq!(
            tracker.failing_calls,
            vec!["pytest -q tests/test_downstream_regressions.py"]
        );

        for (cmd, code) in extract_codex_exec_outcomes("exec", &input, &pass_resp) {
            if code != 0 {
                tracker.record_failing_call(&cmd);
            } else {
                tracker.clear_failing_call(&cmd);
            }
        }
        assert!(
            tracker.failing_calls.is_empty(),
            "{:?}",
            tracker.failing_calls
        );
    }

    #[test]
    fn codex_exec_multi_command_script_with_mixed_exit_codes() {
        let input = json!(
            "text(await tools.exec_command({cmd:\"cargo fmt --check\"}));\ntext(await tools.exec_command({cmd:\"cargo test -p tkmd\"}));"
        );
        let response = json!([
            {"type": "input_text", "text": "Script completed\nWall time 1.2 seconds\nOutput:\n"},
            {"type": "input_text", "text": "{\"chunk_id\":\"a1\",\"exit_code\":0,\"output\":\"\"}"},
            {"type": "input_text", "text": "{\"chunk_id\":\"a2\",\"exit_code\":101,\"output\":\"test failed\"}"}
        ]);
        let outcomes = extract_codex_exec_outcomes("exec", &input, &response);
        assert_eq!(
            outcomes,
            vec![
                ("cargo fmt --check".to_owned(), 0),
                ("cargo test -p tkmd".to_owned(), 101),
            ]
        );

        let mut tracker = ContextBudgetTracker::default();
        tracker.record_failing_call("cargo fmt --check");
        for (cmd, code) in outcomes {
            if code != 0 {
                tracker.record_failing_call(&cmd);
            } else {
                tracker.clear_failing_call(&cmd);
            }
        }
        assert_eq!(tracker.failing_calls, vec!["cargo test -p tkmd"]);

        // Count mismatch falls back to the whole input script text.
        let mismatch_response = json!([
            {"type": "input_text", "text": "{\"chunk_id\":\"a1\",\"exit_code\":1,\"output\":\"err\"}"}
        ]);
        let fallback = extract_codex_exec_outcomes("exec", &input, &mismatch_response);
        assert_eq!(fallback, vec![(input.as_str().unwrap().to_owned(), 1)]);
    }

    #[test]
    fn codex_exec_backtick_cmd_form() {
        let input = json!("tools.exec_command({cmd:`sed -n '1,5p' a.py\\nrg -n foo`})");
        let response = json!(
            "Script completed\nWall time 0.2 seconds\nOutput:\n{\"chunk_id\":\"b1\",\"exit_code\":1,\"output\":\"rg: no match\"}"
        );
        let outcomes = extract_codex_exec_outcomes("exec", &input, &response);
        assert_eq!(
            outcomes,
            vec![("sed -n '1,5p' a.py\nrg -n foo".to_owned(), 1)]
        );

        let mut tracker = ContextBudgetTracker::default();
        for (cmd, code) in outcomes {
            if code != 0 {
                tracker.record_failing_call(&cmd);
            } else {
                tracker.clear_failing_call(&cmd);
            }
        }
        assert_eq!(tracker.failing_calls, vec!["sed -n '1,5p' a.py rg -n foo"]);
    }

    #[test]
    fn enrich_codex_rollout_function_call_shell_records_and_clears_open_tasks() {
        let dir = tempfile::tempdir().unwrap();
        let rollout = dir.path().join("rollout.jsonl");
        let lines = [
            json!({
                "type": "response_item",
                "payload": {
                    "type": "function_call",
                    "call_id": "fc_1",
                    "name": "exec_command",
                    "arguments": "{\"cmd\":\"cargo test -p tkmd\"}"
                }
            })
            .to_string(),
            json!({
                "type": "response_item",
                "payload": {
                    "type": "function_call_output",
                    "call_id": "fc_1",
                    "output": "{\"exit_code\":101,\"output\":\"test failed\"}"
                }
            })
            .to_string(),
            json!({
                "type": "response_item",
                "payload": {
                    "type": "function_call",
                    "call_id": "fc_2",
                    "name": "shell",
                    "arguments": "{\"command\":[\"bash\",\"-lc\",\"python - <<'PY'\\nraise RuntimeError('boom')\\nPY\"]}"
                }
            })
            .to_string(),
            json!({
                "type": "response_item",
                "payload": {
                    "type": "function_call_output",
                    "call_id": "fc_2",
                    "output": {"output": "traceback", "metadata": {"exit_code": 1}}
                }
            })
            .to_string(),
            json!({
                "type": "response_item",
                "payload": {
                    "type": "function_call",
                    "call_id": "fc_3",
                    "name": "exec_command",
                    "arguments": "{\"cmd\":\"cargo test -p tkmd\"}"
                }
            })
            .to_string(),
            json!({
                "type": "response_item",
                "payload": {
                    "type": "function_call_output",
                    "call_id": "fc_3",
                    "output": "{\"exit_code\":0,\"output\":\"ok\"}"
                }
            })
            .to_string(),
        ];
        std::fs::write(&rollout, lines.join("\n") + "\n").unwrap();

        let mut tracker = ContextBudgetTracker::default();
        enrich_codex_tracker_from_rollout(&rollout, dir.path(), &mut tracker);
        assert_eq!(tracker.failing_calls, vec!["python - <<'PY'"]);
    }

    #[test]
    fn enrich_codex_rollout_merges_dedupes_and_caps_failing_calls() {
        let dir = tempfile::tempdir().unwrap();
        let rollout = dir.path().join("rollout.jsonl");
        let mut lines = Vec::new();
        for idx in 0..9 {
            let call_id = format!("call_{idx}");
            let cmd = if idx == 0 {
                "pytest -q tests/x.py".to_owned()
            } else {
                format!("cargo test -p pkg_{idx}")
            };
            lines.push(
                json!({
                    "type": "response_item",
                    "payload": {
                        "type": "custom_tool_call",
                        "call_id": call_id,
                        "name": "exec",
                        "input": format!("text(await tools.exec_command({{cmd:\"{cmd}\"}}))")
                    }
                })
                .to_string(),
            );
            lines.push(
                json!({
                    "type": "response_item",
                    "payload": {
                        "type": "custom_tool_call_output",
                        "call_id": format!("call_{idx}"),
                        "output": [{"type": "input_text", "text": "{\"chunk_id\":\"a\",\"exit_code\":1,\"output\":\"F\"}"}]
                    }
                })
                .to_string(),
            );
        }
        std::fs::write(&rollout, lines.join("\n") + "\n").unwrap();

        let mut tracker = ContextBudgetTracker::default();
        tracker.record_failing_call("existing fail");
        tracker.record_failing_call("pytest -q tests/x.py");

        enrich_codex_tracker_from_rollout(&rollout, dir.path(), &mut tracker);
        assert_eq!(tracker.failing_calls.len(), MAX_FAILING_CALLS);
        assert_eq!(tracker.failing_calls[0], "cargo test -p pkg_1");
        assert_eq!(tracker.failing_calls[7], "cargo test -p pkg_8");
    }
}
