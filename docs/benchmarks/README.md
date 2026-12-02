# Tokenimum Agent Benchmarks

Harness design, anti-cheat rules, `--dry-run` and the quota estimator: [bench/agents/README.md](../../bench/agents/README.md).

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
