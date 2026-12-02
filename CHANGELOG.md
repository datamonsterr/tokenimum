# Changelog

All notable changes to `tokenimum` are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.1.8] - 2026-12-02

### Fixed
- **Codex context-budget state content (#81):** Extract edited `key_paths` from Codex `apply_patch` and `exec`/shell `PostToolUse` calls (plus rollout `custom_tool_call`s), record assistant progress statements from rollout `AgentMessage` / `message` items and `Stop` `last_assistant_message` as `decisions`, track failing commands in `open_tasks` (`Resolve failing call: <cmd>`)—including nested `exec_command` exit codes read from the rollout and inside Codex `exec` JS orchestration calls—and clear them on later success, and include Goal, Decisions, Open tasks, Key paths, and a read-state-file instruction in `post_compaction_message` capped at 4000 chars with word-boundary goal truncation.

## [0.1.7] - 2026-12-02

### Fixed
- **Codex post-compaction state file creation and re-injection (#77, #79):** When a compaction `SessionStart` (`source = "compact"`) arrives with `context_budget` enabled, `tkmd` now writes or refreshes the state file (`md` + `json`) from the session tracker after every compaction (even if no state file existed yet, e.g. during a single-turn `codex exec` run before `Stop` triggers `MeasureContext`), records `context_budget.state_written`, and queues the resume summary for re-injection via `SessionStart` `hookSpecificOutput.additionalContext`.

### Changed
- **Dependencies & geiger baseline (#79):** Replaced yanked `pin-project-lite` with `0.2.19` in `Cargo.lock` and updated `docs/geiger-baseline.json` accordingly.

## [0.1.6] - 2026-12-02

### Fixed
- **Codex context budget uses last model call (#74):** `latest_context_tokens` now uses the final model call's usage (`Turn::last_call_usage`) reported by the Codex rollout reader (`last_token_usage`) instead of summing all model calls in a turn, preventing multi-call `codex exec` turns from falsely crossing `threshold_tokens` while keeping turn and ledger totals unchanged.

## [0.1.5] - 2026-12-02

### Fixed
- **Daemon startup race (#72, closes #63):** `tkmd` binds `tkmd-monitor.sock` before `tkmd.sock`, so seeing the hook socket implies the monitor socket exists. `tkm init` waits up to 5 s for a half-started daemon, and `tkm doctor` retries a missing monitor socket for 2 s.

### Documentation
- **Agent benchmark harness and agy results (#48):** Added the agent benchmark harness (`bench/agents/`) and documented the Antigravity CLI benchmark results (`docs/benchmarks/`).

## [0.1.4] - 2026-12-02

### Fixed
- **agy 1.5.x hook events (#69, closes #68):** `tkm-hook` and the agy adapter read the event name from `hookEventName`, which agy 1.5.21 sends as a common field. Before this, every agy hook event was dropped.
- **Skill version stamp (#71, closes #67):** A skill file that differs only in its version stamp now counts as current, and a changed skill body is a `warn` (`run tkm init`). Skill problems no longer record a fold-only fallback, so upgrading the CLI no longer turns working hooks off.

## [0.1.3] - 2026-12-02

### Fixed
- **Fold-only init no longer deletes wrapped hooks (#64):** Fold-only `tkm init` and `tkm uninstall` remove only plain `tkm-hook` entries. Wrapped entries (`agent-hook tokenimum --host <h> --event <e>`) stay byte-identical and init reports `<host>: wrapped hooks left in place`. `tkm init --dry-run` now lists every hook file a fold-only plan would modify.
- **Doctor clears stale fallbacks (#64):** `tkm doctor` always checks real hook presence, clears a stored fold-only fallback when hooks are present, and warns (`run tkm init to switch to hooks`) when the install record is fold-only but hooks exist.

## [0.1.2] - 2026-12-02

### Fixed
- **Concurrent store opens (#61, closes #51):** Opening the store while another process is creating or migrating it now waits (retrying `SQLITE_BUSY`/`SQLITE_LOCKED` during the WAL switch and migrations) instead of failing with `database is locked`. This removes the intermittent `reprice ledger` / `flush` / `fold` lock errors on fresh installs and busy machines.

## [0.1.1] - 2026-12-02

### Fixed
- **Wrapped tokenimum hooks (#58, closes #57):** `tkm doctor`, `tkm init` and `tkm uninstall` recognise hooks that run `tkm-hook` through a wrapper (`agent-hook tokenimum --host <h> --event <e>`). `init` no longer duplicates or rewrites those entries, and a stored doctor fallback no longer stops `init` from installing hooks that are actually missing.
- **Proxy ledger writes (#59, closes #56):** The keep-alive and routing ledger writer retries transient `database is locked` errors, reports persistent failures to `errors.log`, and drains queued writes on shutdown instead of dropping them silently.
- **Feature descriptions (#55):** `tkm features list` describes the shipped decision provider and the context budget, routing and keep-alive features accurately.

### Added
- **Optional Clairic fact extraction (#54, closes #47, ADR 0058):** `features.fact_extraction_model` (off by default) proposes facts from redacted session evidence through Cloudflare Clairic. Candidates go through the normal fact filter.

## [0.1.0] - 2026-12-02

### Added
- **Feature registry and live toggles (#45, ADR 0053):** Central `tkm-config::features` registry with `[features]` boolean gates, repository trust boundaries (`repo_can_enable`), `tkm features list|on|off`, live reload in `tkmd`, and a `Features` pane (`7`) in `tkm top`.
- **Cloudflare Workers AI decision provider (#46, ADR 0055):** Default `decide.provider = "cloudflare"` using `@cf/cloudflare/clef-flash` with confidence-gated escalation to `@cf/cloudflare/clef`, `~/.config/tokenimum/cloudflare.env` credential loading (`0600`), and refreshed OpenRouter fallback chain.
- **Prompt-cache keep-alive proxy (#50, ADR 0054):** Optional local pass-through proxy (`tkm proxy enable|disable|status`) for Anthropic API-key logins (`ANTHROPIC_API_KEY` / `apiKeyHelper`), keeping idle prompt caches warm up to `keepalive.idle_limit` (`3h`), while refusing subscription/OAuth credentials.
- **Per-session context budget (#49, ADR 0056):** Tracks latest context size (`input + cache_read + cache_write`), writes redacted `.md`/`.json` snapshots under `<data_dir>/context-state/`, steers compaction at `context_budget.threshold_tokens` (`100000`), and offers orchestrator restart-with-state hints.
- **Cache-aware model routing (#52, ADR 0057):** Optional per-turn routing of routine Anthropic API-key turns (`claude-opus-5-5` → `claude-sonnet-5-5`) gated by Clef confidence, `routing.always_strong` roles, cache-write cost checks, and sticky routing.
- **Cross-platform release & installer improvements (#26, #30):** Static Linux musl (`x86_64`, `aarch64`) and macOS (`x86_64`, `aarch64`) release archives, `install.sh` and Windows WSL2 `install.ps1`, and `tkmd` built with the `web` dashboard feature enabled by default in release archives.

### Fixed
- **Daemon lifecycle and single-instance locking (#31, #33):** Enforced one `tkmd` per data directory, managed start from `tkm-hook`, and clearer diagnostics when `ui.web.enabled` or bind fails.
- **Ledger pricing and TUI/status display (#29, #34, #35, #36):** Fixed live ledger pricing, stale skill evidence, `tkm status` empty-list formatting (`none`), Spend sparkline data source, and blank TUI panes.
- **Decision client (#5) and CI stability (#6, #32, #37):** Improved `tkm-decide` reliability and benchmark/CI workflow caching.

## [0.0.0] - 2026-10-30

### Added
- Initial preview release: `tkm`, `tkm-hook`, and `tkmd` binaries, eight host adapters (Claude Code, Codex, Antigravity, Cursor, Kimi Code, Codewhale/DeepSeek, opencode, Pi), SQLite store, repository facts, loop guard, tool pruning, `tkm top` TUI, and optional web dashboard.
