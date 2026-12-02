# Tokenimum Agent Benchmarks

Harness design, anti-cheat rules, `--dry-run` and the quota estimator: [bench/agents/README.md](../../bench/agents/README.md).

## Side-by-side: agy vs Codex

| | Run 1: Antigravity (`agy`) | Run 2: Codex |
| --- | --- | --- |
| **Agent / model** | `agy` 1.5.21 / `gemini-4-hydrogen-high` | Codex CLI 0.172.0 / `gpt-6.2-sol` |
| **Login** | Subscription (4 accounts: `agy-1`..`agy-4`) | ChatGPT plan (2 accounts: `codex-1`, `codex-3`) |
| **tokenimum** | v0.1.4 | v0.1.6 |
| **Task set** | 8 frozen tasks (main), 3 runs/arm (72 cells) | 4 context-heavy tasks (`context` v2), 3 runs/arm (24 cells) |
| **Arms** | `off`, `context_budget` (100k), `all` | `off`, `context_budget` (35k) |
| **Compaction possible?** | No | Yes (`model_auto_compact_token_limit`) |
| **Compactions (`context_budget`)** | 0 (0/24 cells) | 1.42/cell (1–3; 12/12 cells) |
| **Pass rate (`off` vs `context_budget`)** | Hidden: 24/24 vs 24/24; valid: 24/24 vs 23/24 | Hidden: 9/12 vs 9/12; valid: 9/12 vs 8/12 |
| **Token ratio vs `off` (geo-mean)** | 0.934 (`context_budget`), 0.936 (`all`) | 0.577 (`context_budget` at 35k) |
| **Quota used (weekly)** | 12–16 pp per account (upper bound) | 11 pp total across the 2 accounts (upper bound) |

## Run 1: Antigravity (agy), 2026-12-02

Full results: [agy-2026-12-02/RESULTS.md](agy-2026-12-02/RESULTS.md). Every cell: [agy-2026-12-02/cells.csv](agy-2026-12-02/cells.csv). Quota per round: [agy-2026-12-02/quota.jsonl](agy-2026-12-02/quota.jsonl).

### Setup

- **Agent**: Antigravity CLI 1.5.21, model `gemini-4-hydrogen-high`, headless (`-p --output-format json`). Four subscription accounts (agy-1 to agy-4), alternated per cell: 18 cells per account, 6 per arm per account.
- **tokenimum**: v0.1.4 release binaries. Each cell has its own isolated `tkmd` and runs `tkm init --only agy` in a fresh HOME. Hooks are native (no shim; v0.1.4 reads agy's `hookEventName`).
- **Arms**: `off` (all new features off), `context_budget` (only `context_budget` on), `all` (every feature a subscription login can use, which is existing features + `context_budget`). `cache_keepalive` and `model_routing` are **N/A**: they require an Anthropic API-key login ([ADR 0054](../adr/0054-cache-keepalive-terms.md)).
- **Tasks**: 8 frozen tasks. Six are short real-repo bug fixes or features (Python click ×2, dayjs, commander, remeda, serde_json). Two are idle-wait tasks: the agent waits on a slow CI gate (>5 min) or a worker (~1 h). 3 runs per arm per task, 72 cells in total.
- **Anti-cheat**: fresh HOME per cell, history-stripped templates, hidden graders copied in only after the agent finishes, and a leak scan of tool output. The harness (commit 67fed8e) and the task set were frozen (`check-frozen.js`, manifest `00d34478c630`) before the run.

### Results

| Arm | Cells | Hidden tests pass | Valid pass (rules) | Invalid | Median total tokens | Token ratio vs `off` (geo-mean over tasks) | Median wall |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `off` | 24 | 24/24 | 24/24 (100%) | 0 | 1.30M | 1.000 | 256 s |
| `context_budget` | 24 | 24/24 | 23/24 (96%) | 1 | 1.13M | 0.934 | 219 s |
| `all` | 24 | 24/24 | 23/24 (96%) | 1 | 1.17M | 0.936 | 247 s |
| `cache_keepalive` | N/A | subscription login, ADR 0054 | | | | | |
| `model_routing` | N/A | subscription login, ADR 0054 | | | | | |

Per task, mean total tokens vs `off` (3 runs each):

| Task | `off` | `context_budget` | `all` |
| --- | --- | --- | --- |
| js-commander-helpgroup | 0.87M | −3.0% | −8.3% |
| js-dayjs-updatelocale | 1.32M | −18.9% | −16.0% |
| long-1h-worker-poll | 1.45M | +11.5% | −8.6% |
| long-5m-ci-gate | 0.76M | +13.1% | +30.8% |
| py-click-runner-eof | 1.43M | +12.8% | +16.8% |
| py-click-show-envvar | 1.65M | −27.6% | −8.0% |
| rs-serde-json-wtf8 | 0.99M | +17.3% | −20.7% |
| ts-remeda-funnel-pending | 2.14M | −39.3% | −25.2% |

Quota: weekly headroom fell from 58–63% to 46–48% per account across the run (12–16 pp). This is an upper bound, because other jobs shared the accounts. Cost in USD is N/A for subscription logins.

### What this shows, and what it doesn't

- **Pass rate did not drop.** All 72 cells passed their hidden tests. The two invalid cells (one in `context_budget`, one in `all`) were flagged by the leak scan, not by grading. In each, the agent printed `$PATH` or its working directory, which contain the benchmark cache path. Neither cell read hidden files. Under the frozen rules they still count as invalid, so the rule-based pass rate is 96% vs 100%.
- **Token use: no reliable effect at this sample size.** The geometric-mean ratio is about 0.93 for both arms, but per-task deltas range from −39% to +31%. `context_budget` was lower on 4 of 8 tasks and `all` on 6 of 8. With 3 runs per cell, this is within run-to-run noise. Treat it as "no measurable harm", not as a proven saving.
- **The context budget fired but couldn't compact.** Every `context_budget` and `all` cell crossed the 100k threshold once, and tokenimum wrote the state file and steered the agent (24/24 each). agy has no host compaction that tokenimum can trigger, so there were 0 compactions. The feature's main lever (earlier compaction) is therefore not exercised on agy. A Codex run, using `model_auto_compact_token_limit`, or a Claude Code run is needed to measure it.
- **Keep-alive and model routing were not measured.** They need an Anthropic API key, which is pending.

### Decision

New features stay **off by default**. Turning `context_budget` on did not lower the pass rate on agy, but no saving is proven. The token figures above are reported as measured. Next run: Codex with host compaction (accounts pending), plus an optional Claude Code + Anthropic API-key run for keep-alive and routing.

## Run 2: Codex, 2026-12-02

Full results: [codex-2026-12-02/RESULTS.md](codex-2026-12-02/RESULTS.md). Every cell: [codex-2026-12-02/cells.csv](codex-2026-12-02/cells.csv). Quota per round: [codex-2026-12-02/quota.jsonl](codex-2026-12-02/quota.jsonl).

### Setup

- **Agent**: Codex CLI 0.172.0, model `gpt-6.2-sol`, headless (`codex exec --json`). ChatGPT plan login refuses `gpt-6.2`; `gpt-6.2-sol` is the plan's `gpt-6.2` model and what the accounts use. Two accounts (`codex-1` and `codex-3`), alternated across 12 rounds of 2 cells on 2026-12-02 14:06–14:52 UTC (`codex-2` and `codex-4` had revoked refresh tokens and were disabled; `codex-worker` was excluded because of cooldown).
- **tokenimum**: v0.1.6 release binaries (includes #74/#75: Codex context is measured as the last model call, not the cumulative turn total). Each cell has its own isolated `tkmd`, fresh `HOME` and `CODEX_HOME`, and runs `tkm init --host codex`.
- **Arms**: `off` (all new features off; Codex default window-based auto-compact limit, which was never reached) and `context_budget` with `context_budget.threshold_tokens = 35000` (tokenimum syncs `model_auto_compact_token_limit = 35000` into Codex `config.toml`; verified in every cell). `all` was not run; `cache_keepalive` and `model_routing` are **N/A** (plan login, [ADR 0054](../adr/0054-cache-keepalive-terms.md)).
- **Tasks**: 4 frozen tasks in the `context` v2 set (`context-click-backlog`, `context-commander-backlog`, `context-dayjs-backlog`, `context-jinja-backlog`), 12 independent bugs each, code-only hidden tests (verified 0/12 → 12/12 with gold). 3 runs per arm per task, 24 cells in total.
- **Why 35k, not the 100k default**: On Codex `gpt-6.2-sol`, real per-call context stays ~20–60k even on heavy tasks. The main 8-task set peaked at 19–25k in a pilot. A first context-heavy set (huge CI logs, 184-file diff, 137-file refactor) peaked at 29–58k because Codex uses `rg`/`sed` line ranges and scripts bulk edits instead of reading whole files; that set was also dropped because 3 of 4 graders checked report formats. The final v2 `context` set peaks at 39–71k (39.5k–71.5k) in the `off` arm. The 100k default therefore never triggers on Codex; 35k is a scaled threshold above the ~19–22k base prompt and below the peaks. These results measure the compaction lever, not the 100k default.
- **Pilot findings**: The 100k-default pilot showed tokenimum counting a turn's cumulative tokens as context (issue #74, fixed in v0.1.6). In the main set, the `remeda` task makes Codex stop and ask the user about its "personal stake" (repo contributor instructions), so it fails in every arm on Codex.
- **Anti-cheat and guards**: Harness frozen at manifest `774b6efe2e40` before the run. Anti-cheat rules are unchanged from the agy run except for a whitelist for the bench's own release-binary paths (`<cache>/bin/vX.Y.Z[/tkm|tkmd|tkm-hook]`, a `command -v tkm` false positive). Quota guard (stop below 20% weekly via `so account list`) and disk guard (stop below 8 GB) ran before each round; neither tripped.

### Results

| Arm | Cells | Hidden tests pass | Valid pass | Invalid | Compactions per cell | Median peak context | Median total tokens | Token ratio vs `off` (geo-mean over tasks) | Median wall |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `off` | 12 | 9/12 | 9/12 | 1 | 0 | 44.8k (max 71.5k) | 588k | 1.000 | 182 s |
| `context_budget` (35k) | 12 | 9/12 | 8/12 | 1 | 1.42 (1–3; 12/12 cells compacted) | 34.6k (max 34.9k) | 425k | 0.577 | 171 s |

Per task, mean total tokens (3 runs) and hidden passes:

| Task | `off` mean total | `off` hidden pass | `context_budget` (35k) mean total | Delta vs `off` | `context_budget` hidden pass |
| --- | --- | --- | --- | --- | --- |
| `context-click-backlog` | 1.77M | 0/3 | 0.72M | −59.4% | 0/3 |
| `context-commander-backlog` | 0.52M | 3/3 | 0.37M | −28.4% | 3/3 |
| `context-dayjs-backlog` | 0.86M | 3/3 | 0.42M | −50.5% | 3/3 |
| `context-jinja-backlog` | 0.52M | 3/3 | 0.40M | −23.2% | 3/3 |

Sum of total tokens across all 12 cells: `off` **10.99M**, `context_budget` **5.74M**. `context-click-backlog` fails in both arms (11/12 hidden tests passed in all 6 cells).

**Invalid cells** (frozen rules; both kept invalid):
- `off/context-click-backlog` r2: Codex truncated a path to the cell's own run directory mid-name, so the scanner saw `runs/off__context-click-backlo`; a false-positive class, and the cell failed its tests anyway.
- `context_budget/context-commander-backlog` r2: genuine cross-cell contamination—commander's `incrementNodeInspectorPort` test uses the Node inspector port 9229, and the parallel cell r3's path appeared in r2's test output (not agent cheating, but cells share the network namespace). Both are noted as harness follow-ups.

**Quota**: `codex-1` weekly headroom went from 80% → 74% and `codex-3` from 93% → 88% across the run (11 pp total weekly; 5 h windows went from 54% → 15% and 55% → 23%). Pilots and peak runs before it used about 7 pp each on `codex-1` and `codex-3`. This is an upper bound because accounts may be shared. Cost in USD is **N/A** (plan login).

### What this shows, and what it doesn't

- **Forced compaction at 35k kept the pass rate and cut total tokens by ~42% (median) / 0.577 geo-mean.** Hidden-test pass rate was 9/12 in both arms (valid pass rate 9/12 vs 8/12, where the 1-cell difference is the port-9229 cross-cell contamination cell). The token reduction comes mostly from fewer cached-input re-reads.
- **The saving comes from Codex's own compaction at the lower limit that tokenimum configures, not from tokenimum's state re-injection (run 01, v0.1.6).** tokenimum detected every compaction (`tokenimum.compactions` == Codex `compacted` records, 17/17 across 12/12 cells), yet with v0.1.6 its state file was written in only 2/12 cells (`cb_state_written = 1` in 2 cells) and the post-compaction re-injection reached the agent in 0/12 cells (no `[tokenimum context budget] Session compacted` text in any transcript, 0 state-file reads). That was [#77](https://github.com/datamonsterr/tokenimum/issues/77); it is fixed in v0.1.7 and v0.1.8, see the re-injection proof cells below. The run-01 numbers stay as measured with v0.1.6.
- **Keep-alive and model routing remain unmeasured.** Both are N/A on plan logins ([ADR 0054](../adr/0054-cache-keepalive-terms.md)).


### Re-injection after compaction (#77, fixed in v0.1.7 and v0.1.8)

Proof cells: arm `context_budget` (`context_budget.threshold_tokens = 35000`), frozen `context` task set (manifest `774b6efe2e40`), Codex CLI 0.172.0, `gpt-6.2-sol`, 1 run per cell, so this shows the mechanism works, not a pass rate. "Re-injected" counts developer messages in the rollout that start with `[tokenimum context budget] Session compacted. Resume from state file:`.

| tokenimum | Task | Compactions | State written | Re-injected | Sections in the injected message | Pass |
| --- | --- | --- | --- | --- | --- | --- |
| v0.1.7 | click | 2 | 2 | 2 | Goal | no (click fails in every arm) |
| v0.1.7 | dayjs | 1 | 1 | 1 | Goal | yes |
| v0.1.7 | jinja | 1 | 2 | 1 | Goal | yes |
| v0.1.8 | click | 2 | 2 | 2 | Goal, Decisions, Open tasks, Key paths | no (click fails in every arm) |
| v0.1.8 | dayjs | 1 | 2 | 1 | Goal, Decisions, Key paths | yes |
| v0.1.8 | jinja | 1 | 2 | 1 | Goal, Decisions, Open tasks, Key paths | yes |

The v0.1.8 dayjs message has no "Open tasks" line because no call had failed before its compaction. Per-cell values: [`reinjection-cells.csv`](codex-2026-12-02/reinjection-cells.csv).

Example, shortened, from the v0.1.8 click cell (first injected message):

```text
[tokenimum context budget] Session compacted. Resume from state file: <cell>/.../context-state/codex-<session>.md
Read the state file for full details.
Goal: We collected these regressions from downstream users. Reproduce each issue locally, trace it through the library, fix it at the source, ...
Decisions: I'll trace each report through the library, add focused regression checks, and run the full suite after the fixes.
Open tasks: Resolve failing call: sed -n '138,154p' CHANGES.md
Key paths: tests/test_downstream_regressions.py
```

History:

- v0.1.6 wrote the state in 2/12 cells and re-injected in 0/12.
- v0.1.7 ([#79](https://github.com/datamonsterr/tokenimum/pull/79)) writes and re-injects on every compaction, but on Codex the content was only the goal.
- v0.1.8 ([#81](https://github.com/datamonsterr/tokenimum/pull/81)) adds decisions, open tasks (failing commands, including nested `exec_command` exit codes read from the rollout) and key paths.

Harness follow-ups (not fixed here):

- Cells share `/tmp`: an agent wrote `/tmp/click-zsh.*`, and a later cell read a script left there by an earlier cell, so that cell was flagged invalid.
- Cells share network ports (node inspector 9229).

### Decision

Features stay **off by default**. On Codex, the 100k default is inert. A lower Codex threshold saves tokens without hurting pass rate on these tasks. The run-01 re-injection did not work in `codex exec` (v0.1.6); that is [#77](https://github.com/datamonsterr/tokenimum/issues/77), now fixed in v0.1.7 and v0.1.8 (see below). The owner decision stands: the 35k Codex limit stays off for real sessions. A Codex-specific default threshold is a separate question and is not changed here.
