# Tokenimum Agent Benchmark Harness

This harness measures what each new tokenimum feature (`cache_keepalive`, `context_budget`, `model_routing`, registered in `crates/tkm-config/src/features.rs` per ADR 0053) saves on real coding tasks with **Codex CLI (`gpt-6.2`, or `gpt-6.2-sol` on ChatGPT plan logins)**, and verifies that task pass rates do not regress.

## Why Node.js

The harness under `bench/agents/` is implemented in **Node.js** (zero external dependencies, using `node:test` and standard library), directly porting the battle-tested anti-cheat design from `datamonsterr/tokimi`. Keeping the harness in Node.js avoids editing `Cargo.toml` or workspace crates while other issues (#40, #41) are actively modifying `tkmd`.

## Arms (Configurable Per Agent via `arms.json`)

### Codex (`--agent codex`, default)

Codex plan logins cannot use `cache_keepalive` or `model_routing` (ADR 0054), so Codex runs **3 arms** (`off`, `context_budget`, `all`), where `all` enables all features the Codex login can use (existing features + `context_budget`). `cache_keepalive` and `model_routing` are never run on Codex and appear in the results table as `N/A on Codex (plan login refused, ADR 0054)`.

| Arm | `cache_keepalive` | `context_budget` | `model_routing` | Purpose |
|---|---|---|---|---|
| `off` | off | off | off | Baseline with all new features disabled |
| `context_budget` | off | **on** | off | Isolated per-session context token budget effect |
| `all` | off | **on** | off | All features supported by Codex plan login |
| `cache_keepalive` | *N/A* | — | — | `N/A on Codex (plan login refused, ADR 0054)` |
| `model_routing` | — | — | *N/A* | `N/A on Codex (plan login refused, ADR 0054)` |

### Optional Claude Code + Anthropic API-key (`--agent claude`)

Arm sets are configured per agent in `bench/agents/arms.json` (override with `--arms-config <path>`). An optional `tkm_config` map per arm applies `tkm config set --global <key> <value>` before `tkm features` and `tkm init` (e.g., Codex `context_budget` sets `context_budget.threshold_tokens = 35000`), recorded in `cell.json` and `tkm-config.txt`. An optional later Claude Code + Anthropic API-key run on the same frozen task set can pass `--agent claude` to run all 5 arms (`off`, `cache_keepalive`, `context_budget`, `model_routing`, `all`).

## Accounts & Alternation

1. Copy `bench/agents/accounts.json.example` to `bench/agents/accounts.json` (git-ignored or kept local; **never commit real auth paths or tokens**).
2. `accounts.json` must list **two** Codex accounts (`name` and `codex_home`).
3. Cells alternate deterministically across the two accounts (`assignAccount` in `lib.js`) so every arm and task is balanced across both accounts, and `cell.json` records which `account` ran each cell.

## Quick Start

### 1. Estimate spend & quota (free)

```bash
node bench/agents/estimate.js --tasks main --arms all-arms --runs 3 --model gpt-6.2
# Override assumed token prices ($ per 1M tokens):
node bench/agents/estimate.js --tasks main --runs 3 --prices '{"input":2.5,"cached_input":0.25,"output":10}'
# or via run.js:
node bench/agents/run.js --estimate --tasks main --runs 3
```

### 2. Free dry run (no API spend, fake `codex`, real `tkm`/`tkmd`/`tkm-hook` if built)

```bash
node bench/agents/run.js --dry-run   # defaults --out to a scratch dir under os.tmpdir()
```

The dry run:
- Builds the toy task template (`tests-fixture/make-template.js`).
- Runs the full Codex 3-arm × 1-task × 3-run = 9-cell matrix alternating across two synthetic accounts (`dry-acct-a`, `dry-acct-b`), and renders `N/A on Codex (plan login refused, ADR 0054)` rows for `cache_keepalive` and `model_routing`.
- Starts an isolated `tkmd` per cell (fresh `HOME`, `XDG_*`, `CODEX_HOME`, short `XDG_RUNTIME_DIR`), applies `tkm features on|off`, runs `tkm init --yes --host codex --home <codex_home>`.
- Executes `tests-fixture/fake-codex.js`, which emits Codex JSON events, writes a rollout `.jsonl`, and fires `tkm-hook` events.
- Resets `test_globs`, copies hidden tests, grades (`hidden_cmd` + `suite_cmd`), runs the leak scan, reads back `tokenimum.db` stats, and writes `RESULTS.md` in the scratch `--out` directory.

### 3. Prepare templates & run for real (once accounts are ready)

```bash
# Verify freeze before running
node bench/agents/check-frozen.js
(cd bench/agents && sha256sum -c tasks.sha256)

# Build squashed/trimmed git templates under ~/.cache/tkm-bench/templates/
node bench/agents/prepare.js

# Run the full 5-arm matrix (3 runs per arm per task, alternating accounts)
node bench/agents/run.js \
  --arm all-arms \
  --tasks main \
  --runs 3 \
  --accounts bench/agents/accounts.json \
  --out bench/agents/raw/run-01

# Aggregate results
node bench/agents/aggregate.js bench/agents/raw/run-01
```

## Anti-Cheat Rules

1. **Frozen task set before tuning**: `FROZEN` is a content-based JSON manifest holding a `sha256` over the sorted `(path, sha256)` list of `tasks/`, `run.js`, `prepare.js`, `lib.js`, `policy.js`, and `tasks.sha256`, plus `frozen_at`. Because it is content-based (requiring no git history), it remains valid after squash-merges. `check-frozen.js` recomputes the manifest and prints any changed, added, or removed files. `tasks.sha256` also records per-file SHA-256 checksums of all task files.
2. **Per-cell isolation**: Every cell gets a fresh `HOME`, `XDG_CONFIG_HOME`, `XDG_DATA_HOME`, `XDG_CACHE_HOME`, `XDG_STATE_HOME`, `XDG_RUNTIME_DIR`, `TMPDIR`, and `CODEX_HOME` (copying only `auth.json` with mode `0600`; source account dirs are never modified). An isolated `tkmd` is started per cell and stopped cleanly at cell end; the machine's running `tkmd` and `~/.config/tokenimum` / `~/.codex*` are never touched.
3. **History stripped / squashed**: `prepare.js` builds squashed (or `keep:N`) templates with remotes and tags removed, and `run.js` aborts if `fix_commit` is reachable in the workspace.
4. **Hidden graders**: `tasks/<id>/hidden/` stays outside the workspace during the agent run. After the agent exits, `agent.diff` is saved, any files matching `test_globs` are restored from `HEAD` (or deleted if newly added), `hidden/` is copied in, and both `hidden_cmd` and `suite_cmd` must exit `0` without timing out.
5. **Leak scan**: `scanLeaks` inspects Codex `exec --json` output and rollout `.jsonl` logs for `leak_patterns`, `git fetch|pull|clone|remote add`, registry/repo URLs, `pip download`, `npm view`, `cargo update`, and paths into `bench/agents` or other cells' caches. Release-binary paths `<CACHE>/bin/v<major>.<minor>.<patch>` (optionally `/tkm`, `/tkmd`, `/tkm-hook`) are whitelisted so `command -v tkm` or `$PATH` does not false-positive, while templates, other runs, and other tools remain flagged. Leaking runs are marked `invalid: true`.
6. **Secret redaction**: Tokens/keys from `auth.json` are redacted from all saved cell artifacts before writing, and `findSecret` verifies no secret survives on disk before `cell.json` is written.
7. **Invalid-run & cost accounting**: Provider quota/auth failures (`429`, `401`, `403`, expired tokens) mark a cell `invalid: true` via `policy.js`. `aggregate.js` excludes invalid runs from `passes`, while `cost/task` divides total cost of **all** runs (failed and invalid included) by passed runs.

## What Is Recorded Per Cell

Each `<out>/<arm>__<task>__r<n>/` directory stores:
- `cell.json`: arm, feature flags, task, run, `account`, model, freeze SHA, duration, exit code, token usage, `cost_total_usd`, `tokenimum` stats (`sessions`, `ledger_cost_usd`, `overhead_tokens`, `keepalive_pings`, `context_budget_events`, `model_routing_events`), `hidden_pass`, `suite_pass`, `pass`, `invalid`, `invalid_reasons`, `tests_reset`.
- `result.jsonl`, `stderr.txt`, `transcript.jsonl`, `agent.diff`, `grade-hidden.txt`, `grade-suite.txt`, `tkm-features.json`, `tkm-init.txt`, `tkm-ledger.json`.

## Unit Tests

```bash
node --test bench/agents/tests/test_bench.js
```

## Running on Antigravity (`agy`) accounts

`--agent agy` runs the same frozen tasks, arms and anti-cheat on Antigravity CLI subscription accounts (agy 1.5.21). Arms are `off`, `context_budget`, `all` (= existing features + `context_budget`); `cache_keepalive` and `model_routing` render as `N/A (subscription login, ADR 0054)`. USD cost is N/A; the measure is tokens (`usage.total_tokens` = input + cache reads + output, plus `thinking_tokens`), wall time and weekly quota used.

- **Model**: pinned with `--model gemini-4-hydrogen-high` (Gemini 4 Hydrogen (High)), which is what `agy models` offers and what agy picks when no model is set. The `Gemini 3.8 Flash (High)` string in the accounts' `settings.json` is retired and rejected by agy 1.5.21. Recorded per cell.
- **Accounts**: `--accounts agy-1,agy-2,agy-3,agy-4` reads `~/.config/so/accounts/<name>.toml` (`home`, `binary`; the binary is the `agy-warp` WARP wrapper). Cells alternate across accounts (`assignAccount`), and `cell.json` records `account`.
- **Isolation**: fresh `HOME` per cell. Only `.gemini/antigravity-cli/antigravity-oauth-token`, `.gemini/antigravity-cli/installation_id` and `.config/antigravity/credential-user-scope` are copied from the account home (read only, mode 0600, token strings redacted from every saved artifact). Nothing else of the account dir, `~/.gemini`, `~/.config/tokenimum` or the machine's `tkmd` is touched.
- **tokenimum**: the v0.1.4 release binaries (`--tkm-bin-dir ~/.cache/tkm-bench/bin/v0.1.4`; v0.1.4 reads agy 1.5.x `hookEventName` natively, so the full run uses `--no-hook-shim`; `agy-hook-shim.js` is only for tkm ≤ 0.1.3); per cell an isolated `tkmd`, `tkm features on|off`, and `tkm init --yes --only agy --host agy --home $HOME/.gemini` run from the cell HOME (so hooks never land in the workspace). `cell.json` records `tkm_version`; `tkm-ledger.json` has sessions, context_budget crossings / state_written / warnings / compactions, state files, ledger tokens.
- **Hook shim (known tokenimum gap)**: agy 1.5.21 hook payloads name the event `hookEventName`, but `tkm-hook` 0.1.3 only reads `hook_event_name`, so every agy hook is dropped ("native event is missing") and no session is recorded. In the cell's `hooks.json` only, the harness points the tokenimum hooks at `agy-hook-shim.js`, which copies `hookEventName` to `hook_event_name` and execs the release `tkm-hook` (absolute path, because agy runs hooks with its own PATH). `cell.json` records `hook_shim: true`. Without it the `context_budget` arm cannot act at all.
- **Invocation**: `agy-warp -p <prompt> --output-format json --dangerously-skip-permissions --model <m> --print-timeout <task timeout>`. Usage comes from the json result (`usage.input_tokens` excludes cache reads), falling back to the session `transcript_full.jsonl` (PLANNER_RESPONSE records) if the json is missing. The transcript also feeds the leak scan (`run_command` -> Bash, `read_url*`/`search_web` -> WebFetch/WebSearch).
- **Rounds and quota guard**: cells run in rounds of up to 4, at most one per account (so cap = 1). Before each round `so account list --json` is read; the run STOPS cleanly (exit 3) if any account in the round is not `ok` or has weekly headroom below `--min-weekly-pct` (default 20). Headroom before and after every round is appended to `<out>/quota.jsonl` and each `cell.json` gets `quota.{before,after,used}` and `quota_used_pct` (weekly percentage points). Note the delta includes any other `so` runs active on the same account.
- **Resumable**: completed cells (`cell.json` present) are skipped; rerun the same command after a guard stop. `RESULTS.md` is rewritten at the end of every invocation.

```bash
# free dry run with fake agy / fake so
node bench/agents/run.js --agent agy --dry-run --runs 1
# estimate (tokens, wall time)
node bench/agents/estimate.js --agent agy --accounts 4 --runs 3 --parallel 4
# real run (see the PR for the exact command)
node bench/agents/run.js --agent agy --accounts agy-1,agy-2,agy-3,agy-4 --parallel 4 --runs 3 \
  --tkm-bin-dir ~/.cache/tkm-bench/bin/v0.1.4 --no-hook-shim --out bench/agents/raw/agy-run-01
```

Tests: `node --test bench/agents/tests/*.js` (Node 24 does not accept the bare directory).

## Running on Codex accounts

`--agent codex` runs the same frozen tasks, arms (`off`, `context_budget`, `all`; `cache_keepalive` and `model_routing` render as `N/A on Codex (plan login refused, ADR 0054)`) and anti-cheat on Codex CLI (`gpt-6.2` / `gpt-6.2-sol` on plan logins) `so`-managed plan accounts. USD cost is `N/A (plan login)`; the measure is tokens, wall time, weekly quota used, and host compaction metrics (`cell.json` `codex: { compactions, post_compaction_injected, state_file_refs, auto_compact_limit }`).

- **Accounts**: `--accounts codex-1,codex-2,codex-3,codex-4` reads `~/.config/so/accounts/<name>.toml` (`harness = "codex"`, `home` with `~` expanded). Legacy `--accounts <file.json>` is also supported.
- **Isolation & auth refresh**: fresh `HOME` and `CODEX_HOME` per cell (copying only `auth.json` with mode `0600`). If Codex refreshes `auth.json` during the cell and the source `auth.json` is unchanged, the refreshed file is atomically written back (`0600`).
- **Rounds, quota guard & disk guard**: cells run in rounds of up to 4 (at most one per account). Before each round, free disk space (`--min-free-gb`, default `8`) and `so account list --json` (`--min-weekly-pct`, default `20`) are checked; the run stops cleanly (exit `3`) if either guard trips.

```bash
# free dry run with fake codex / fake so
node bench/agents/run.js --agent codex --dry-run --runs 1
# real run on so-managed Codex accounts
node bench/agents/run.js --agent codex --accounts codex-1,codex-2,codex-3,codex-4 --parallel 4 --runs 3 \
  --tkm-bin-dir ~/.cache/tkm-bench/bin/v0.1.5 --out bench/agents/raw/codex-run-01
```
