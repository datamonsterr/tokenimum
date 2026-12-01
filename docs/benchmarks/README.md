# Tokenimum Agent Benchmarks

> **Status: Pending Codex accounts.**
> Benchmark results will be published here once two Codex accounts with `gpt-6.2` access are available and the full 5-arm matrix has been run.

See [bench/agents/README.md](../../bench/agents/README.md) for the harness design, anti-cheat rules, free `--dry-run`, and spend/quota estimator (`node bench/agents/estimate.js`).

## Planned Matrix

- **Agent**: Codex CLI (`gpt-6.2`) across 2 alternating accounts
- **Arms (Codex)**: `off`, `context_budget`, `all` (`all` = existing features + `context_budget`; `cache_keepalive` and `model_routing` are `N/A on Codex (plan login refused, ADR 0054)`). Configurable per agent in `bench/agents/arms.json` for optional Claude Code + Anthropic API-key runs (`off`, `cache_keepalive`, `context_budget`, `model_routing`, `all`).
- **Tasks**: 8 frozen tasks (6 short real-repo fixes/features + 2 long idle-wait sessions at `>5 min` and `>1 h`), `>= 3` runs per arm per task (`72` total Codex runs)
- **Metrics**: pass rate, cost per task, input/cached/output tokens, quota used, keep-alive pings, context budget events, model routing events
