# ADR 0056: Per-session context budget (#41)

Date: 2026-12-02. Status: accepted.

## Context

Long-running coding sessions—especially orchestrator-launched subagent sessions—regularly grow to 300k–600k tokens without compacting, inflating latency and cost. `tkmd` already observes hook events and reads host session logs, and `features.context_budget` is registered in `tkm-config::features` (default `false`, `repo_can_enable = true`, live-reloaded per ADR 0053).

## Decision

1. **Context measurement.** `tkmd` tracks per-session context size as the latest turn's `input + cache_read + cache_write` tokens (`Usage::context_tokens()`). Measurement comes from `HookEvent::usage` when reported (e.g., Codewhale `turn_end`) and asynchronously from the host session log (`Effect::MeasureContext` on `turn_end`, never blocking the synchronous `tool_done` hot path). Measured values are stored in `sessions.context_tokens` (SQLite migration `V012`), broadcast in `MonitorMessage::Session` (`SessionUpdate::context_tokens`), and shown in `tkm status` and `tkm top` session rows.

2. **Threshold, prepare ratio, and hysteresis.**
   - `context_budget.threshold_tokens` (default `100000`).
   - `context_budget.hysteresis_tokens` (default `20000`).
   - `context_budget.prepare_ratio` (default `0.85`).
   - For hosts with a documented config-level auto-compaction threshold (Codex `model_auto_compact_token_limit`), `tkm init` and `tkm features on/off context_budget` synchronize `model_auto_compact_token_limit = threshold_tokens` in `<codex_home>/config.toml` through the reversible install manifest (`tkm uninstall` and feature-off restore the previous value; never touched while the feature is off). Claude Code has no config-level token threshold in `settings.json` (only the percentage env var `CLAUDE_AUTOCOMPACT_PCT_OVERRIDE`), so it is not modified.
   - Steering fires at `round(threshold_tokens * prepare_ratio)` (default `85000`) for hosts with native auto-compaction (instructing the agent that compaction is imminent and to update the state file immediately) and at `threshold_tokens` for hosts without.
   - Each session starts `armed = true`. Crossing the steering threshold while armed disarms the tracker (`armed = false`) and triggers one snapshot + steering cycle. It re-arms only when `tokens <= steer_threshold - hysteresis_tokens` or when a compaction event is observed (`SessionStart` with `source = "compact"`).

3. **State file schema and location.**
   - Written under `<data_dir>/context-state/<host>-<sanitized_session_id>.{md,json}` (never inside the repository).
   - Markdown uses fixed headings: `## Goal`, `## Decisions`, `## Open Tasks`, `## Key Paths`, `## Verified Facts`.
   - The JSON twin (`ContextStateFile`, `version: 1`) mirrors `host`, `session_id`, `repo_key`, `repo_label`, `context_tokens`, `threshold_tokens`, `goal`, `decisions`, `open_tasks`, `key_paths`, `verified_facts`, and `updated_at_ms`.
   - Built from what `tkmd` already knows (session prompts, recent decisions/redirects, `FileEdit` paths, failing tool calls, and active repository facts from `Store`).

4. **Privacy and redaction.** All text fields (`goal`, `decisions`, `open_tasks`, `key_paths`, `verified_facts`, `repo_label`) pass through `tkm_decide::redact::Redactor` (secrets, credentials, home paths, and environment secrets) before writing either file.

5. **Per-host behaviour and orchestrator runs.**
   - **Native auto-compaction (`codex`):** `model_auto_compact_token_limit` is set to `threshold_tokens` via the install manifest; steering fires at `prepare_ratio * threshold_tokens` (`"compaction is imminent: update <state file> now ..."`), and Codex auto-compacts at `threshold_tokens`.
   - **Other hosts with a proven live injection channel (`claude`, `agy`, `cursor`, `deepseek`, `opencode`, `pi` when not `FoldOnly`):** receive a steering message at `threshold_tokens` via `pending_inject` / `ReplyAction::Inject` to update the state file and compact (with a one-line user instruction where the agent cannot trigger compaction itself; see [context-compaction.md](../verified/context-compaction.md)).
   - **Hosts without a live injection channel (`kimi`, or any host in `FoldOnly` mode):** still write the state file and record a `context_budget.warning` event surfaced in `tkm status`.
   - **Orchestrator-launched sessions (`SUPERORCHESTRATOR_RUN_ID` / `tkm-integrations::superorchestrator::RunDetector`):** additionally note that `superorchestrator` has no live restart-with-state API and point the parent to `fork_agent` / `spawn_agent` referencing the state file path, falling back to compaction.
   - **Post-compaction (`SessionStart` with `source = "compact"`):** `tkmd` re-arms the tracker, records `context_budget.compacted`, and injects the state file path plus a short summary.

6. **Observability.** `tkmd` records `context_budget.crossed`, `context_budget.state_written`, `context_budget.compacted`, and `context_budget.warning` in `events` for `tkm status` and the #43 benchmark.

## Consequences

- Default-off (`features.context_budget = false`); toggling it in config takes effect on the next turn without restarting `tkmd`.
- No changes are made to host config files or `tkmd` proxy modules (#40).
