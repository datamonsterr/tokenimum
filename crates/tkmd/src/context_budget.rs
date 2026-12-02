//! Per-session context budget tracking, state-file snapshots, steering, and post-compaction
//! re-injection (#41).

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tkm_core::facts::render;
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
const MAX_KEY_PATHS: usize = 32;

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
    /// Repository-relative paths touched in this session.
    pub key_paths: BTreeSet<String>,
    /// Most recent failing tool summary, if any.
    pub last_error_call: Option<String>,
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
            key_paths: BTreeSet::new(),
            last_error_call: None,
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

    /// Records a decision or redirect summary for state-file summaries.
    pub fn record_decision(&mut self, note: &str) {
        let trimmed = note.trim();
        if trimmed.is_empty() {
            return;
        }
        if self.recent_decisions.len() >= MAX_RECENT_DECISIONS {
            self.recent_decisions.remove(0);
        }
        self.recent_decisions
            .push(trimmed.chars().take(300).collect());
    }

    /// Records a touched path from a tool call.
    pub fn record_path(&mut self, path: &Path) {
        if self.key_paths.len() >= MAX_KEY_PATHS {
            return;
        }
        let text = path.to_string_lossy();
        if !text.is_empty() {
            self.key_paths.insert(text.into_owned());
        }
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

/// Builds the post-compaction re-injection message with the state file path and a short summary.
#[must_use]
pub fn post_compaction_message(md_path: &Path, state: Option<&ContextStateFile>) -> String {
    let mut out = format!(
        "[tokenimum context budget] Session compacted. Resume from state file: {}",
        md_path.display()
    );
    if let Some(state) = state {
        if !state.goal.is_empty() {
            let _ = write!(out, "\nGoal: {}", state.goal);
        }
        if !state.open_tasks.is_empty() {
            let _ = write!(out, "\nOpen tasks: {}", state.open_tasks.join("; "));
        }
        if !state.key_paths.is_empty() {
            let _ = write!(out, "\nKey paths: {}", state.key_paths.join(", "));
        }
    }
    out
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

        let goal = input
            .tracker
            .recent_prompts
            .first()
            .map(|p| redactor.redact(p))
            .unwrap_or_default();
        let decisions = input
            .tracker
            .recent_decisions
            .iter()
            .map(|d| redactor.redact(d))
            .collect();
        let mut open_tasks: Vec<String> = input
            .tracker
            .recent_prompts
            .last()
            .filter(|_| input.tracker.recent_prompts.len() > 1)
            .map(|p| vec![redactor.redact(p)])
            .unwrap_or_default();
        if let Some(err) = &input.tracker.last_error_call {
            open_tasks.push(format!("Resolve failing call: {}", redactor.redact(err)));
        }
        let key_paths = input
            .tracker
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
