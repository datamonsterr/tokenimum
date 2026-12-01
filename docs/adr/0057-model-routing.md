# ADR 0057: Per-turn proxy model routing

Status: Accepted 2026-12-02 (issue #42).

## Context

In agentic coding sessions, many turns are mechanical follow-ups (formatting, running tests, listing files, trivial edits) while other turns involve planning, architecture, debugging, or code review. Routing routine turns to a cheaper model (for example, `claude-sonnet-5-5` instead of `claude-opus-5-5`) can reduce token spend, but doing so naively can hurt task success or *increase* cost because Anthropic prompt caching is **per model**.

Per [ADR 0054](0054-cache-keepalive-terms.md), `tkmd`'s local pass-through proxy (`127.0.0.1:<port>`) operates **only for Anthropic API-key logins** (`x-api-key`, never `Authorization: Bearer ...` subscription OAuth or unknown login types) and requires explicit user opt-in.

## Decision

### 1. Gate and Opt-In
Model routing runs inside `tkmd::proxy` on `POST /v1/messages` requests only when **all** of the following hold:
- `LoginKind::ApiKey` is detected (`x-api-key` present, no `Authorization: Bearer ...`). Subscription OAuth and unknown logins are passed through untouched.
- `features.model_routing = true` (default `false`; `repo_can_enable = false` per [ADR 0053](0053-feature-registry.md)).
- The active harness is listed in `routing.hosts` (default `[]`, restricted from repository configs) and `hosts.<name>.enabled = true`.
- The requested `model` matches a configured `strong` model in `routing.pairs` for that harness. Unknown models are never rewritten.
- When downgrading, **only** the JSON `model` field is rewritten; all other request fields and headers remain unchanged.

### 2. Model Pairs and Cited Anthropic Model IDs
Default `routing.pairs`:
- `claude:claude-opus-5-5=claude-sonnet-5-5`

Model IDs and pricing are taken from Anthropic's official model documentation ([Anthropic Models Overview][1], accessed 2026-12-02):
- `claude-opus-5-5`: $4 / MTok input, $20 / MTok output, $0.20 / MTok cache read, $5.00 / MTok 5m cache write (1.25×) / $8.00 / MTok 1h cache write (2.0×).
- `claude-sonnet-5-5`: $2 / MTok input, $10 / MTok output, $0.10 / MTok cache read, $2.50 / MTok 5m cache write (1.25×) / $4.00 / MTok 1h cache write (2.0×).

### 3. Conservative Clef Gate
For eligible turns, `tkmd` queries `tkm-decide` (`Purpose::ModelRouting`, configured provider defaulting to Cloudflare `@cf/cloudflare/clef-flash` per [ADR 0055](0055-cloudflare-decision-provider.md)) with a `Choice` question (`"routine"` vs `"complex"`):
- **Minimum confidence (`routing.min_confidence`, default `0.85`):** Matches the high-precision `0.85` threshold used in `loopguard` ([ADR 0055](0055-cloudflare-decision-provider.md)). Only `"routine"` answers with confidence `>= 0.85` allow an initial downgrade.
- **Timeout (`routing.timeout_ms`, default `300` ms):** Bounds per-turn proxy overhead. Timeout, missing key, budget exhaustion, or any transport/parse error fails open and keeps the original strong model.
- **Caching & Budget:** `Purpose::ModelRouting` caches identical turn digests for 5 minutes in `DecisionCache` (and per-turn in `RouterState`), and all calls are subject to `decide.budget_daily_usd` and `decide.budget_session_usd`.

### 4. "Always Strong" Rules
Planning, review, and orchestration turns are never downgraded. `routing.always_strong` defaults to:
`["orchestrator", "conductor", "pr-reviewer", "planner", "reviewer", "plan_mode", "first_turn"]`

Detection rules (case-insensitive, conservative):
1. `first_turn`: The first `/v1/messages` turn of a session (`turn_count == 0`) always uses the strong model so initial planning and prompt-cache creation stay on the strong tier.
2. `plan_mode`: System prompt text contains `"plan mode is active"`, `"you are in plan mode"`, `"enterplanmode"`, or `"exitplanmode"`.
3. Role / profile markers: `X-Superorchestrator-Role` / `X-Superorchestrator-Profile` headers or the request `system` prompt contain any configured marker in `routing.always_strong` (such as `orchestrator`, `conductor`, `pr-reviewer`, `planner`, `reviewer`).

### 5. Cache-Aware Cost Model and Sticky Routing
Because Anthropic prompt caches are **per model** ([Anthropic Prompt Caching][2]), switching from `strong` to `cheap` on a long-context turn incurs a full `cache_write` on `cheap` (1.25× for 5m TTL, 2.0× for 1h TTL) instead of a `cache_read` on `strong` (0.1×).

Before downgrading, `tkmd::routing::estimate_turn_saving` computes:
```text
expected_saving = cost(strong, prefix_tokens, suffix_tokens, est_output)
                - cost(cheap,  prefix_tokens, suffix_tokens, est_output)
```
using `PriceTable` rates (`cache_read` when that model's cache is warm within TTL, `cache_write` otherwise). If either model lacks cache pricing or `expected_saving <= 0.0`, the downgrade is refused (`cost_rejected`).

Once a session downgrades to `cheap`, **sticky routing** keeps subsequent routine turns on `cheap` (using a `0.65` sticky confidence floor) so `cheap`'s own prompt cache is reused across consecutive routine turns instead of flip-flopping. If `always_strong` triggers or Clef classifies a turn as `"complex"` (or times out/errors), the session switches back to `strong`.

### 6. Privacy: What Goes to Clef
Only a redacted, bounded (`<= 4096` bytes) turn digest leaves the machine:
- **Included:** The last user message with fenced code blocks (` ```...``` `) replaced by `[code]` and secrets/paths redacted by `tkm_decide::redact::Redactor`; recent tool names (`tool_use.name`), redacted short path/command summaries (`[dotenv]` for `.env*` files), and `tool_result` error booleans; message count.
- **Excluded:** Raw source files, fenced code blocks, `.env` contents, credentials, and full conversation history.

### 7. Ledger and Status
`routing_turns` in SQLite records `session_key`, `host`, `original_model`, `routed_model`, `decision`, `confidence`, `estimated_saving_usd`, `realized_cost_usd` (parsed from JSON or SSE `message_start`/`message_delta` usage), and `routed_at`. `tkm status` reports routed-turn count and net estimated saving when `features.model_routing` is enabled.

## Consequences
- Subscription OAuth traffic is never modified.
- Long-prefix turns with small expected output refuse downgrades when cache write cost outweighs savings.
- Users can toggle `features.model_routing` live without restarting `tkmd`.

## Sources
1. [1]: https://platform.claude.com/docs/en/about-claude/models/overview "Anthropic Models Overview"
2. [2]: https://platform.claude.com/docs/en/build-with-claude/prompt-caching "Anthropic Prompt Caching Docs"
