<div align="center">
  <img src="docs/images/logo.svg" alt="tokenimum logo" width="96" height="96">
  <h1>tokenimum</h1>
  <p><strong>A local Rust daemon and hook client that helps coding agents remember your repository, avoid failure loops, and waste fewer tokens.</strong></p>

  <p>
    <a href="https://github.com/datamonsterr/tokenimum/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/datamonsterr/tokenimum/ci.yml?branch=main&label=CI" alt="CI"></a>
    <a href="https://github.com/datamonsterr/tokenimum/releases"><img src="https://img.shields.io/github/v/release/datamonsterr/tokenimum?include_prereleases&label=release" alt="Latest Release"></a>
    <a href="LICENSE"><img src="https://img.shields.io/github/license/datamonsterr/tokenimum" alt="License: Apache-2.0"></a>
  </p>

  <p>
    <a href="#features">Features</a> ·
    <a href="#installation">Install</a> ·
    <a href="#per-agent-setup">Agents</a> ·
    <a href="#configuration">Config</a> ·
    <a href="#privacy-what-leaves-the-machine">Privacy</a> ·
    <a href="#benchmarks">Benchmarks</a>
  </p>
</div>

---

## Why tokenimum?

Coding agents repeatedly pay for the same mistakes and context bloat across sessions in the same repository:

- **Rediscovering repository quirks:** Agents re-run failing commands (e.g., `pytest` instead of `python -m pytest`) every new session unless those facts are captured and injected.
- **Unchecked failure loops:** An agent stuck on a failing build or edit loop burns turns until interrupted.
- **Prompt-cache expiries during idle waits:** In our real-session analysis ([#40](https://github.com/datamonsterr/tokenimum/issues/40)), **90 cache expiries rewrote 18M tokens ($108 of $551 total spend)**—43 of them after sitting idle for more than 1 hour while waiting on workers, CI, or a human.
- **Runaway context growth:** In long-running sessions ([#41](https://github.com/datamonsterr/tokenimum/issues/41)), **orchestrator sessions accounted for 77% of total cost**, with only **1 compaction observed across 217 sessions**, allowing contexts to grow to 300k–600k tokens.

`tokenimum` addresses these with a fast local Rust hook client (`tkm-hook`), a persistent per-user daemon (`tkmd`), and a CLI/TUI (`tkm`).

---

## How it works

![A coding session sends events through hooks and shims to a local daemon (`tkmd`), which tracks turns, folds sessions into SQLite, and optionally calls Cloudflare Workers AI (or OpenRouter) on redacted digests, or fronts opted-in API-key traffic via `tkm proxy`.](docs/images/how-tokenimum-works.png)

1. **Observe a session (`tkm-hook` → `tkmd`):** Host hooks or thin shims forward session, prompt, tool, and stop events over a local Unix socket to `tkmd` (sub-2 ms p50 for native hooks).
2. **Learn repository facts & tool usage:** Idle and completed sessions are folded into SQLite (`tokenimum.db`) to extract verified repository commands/facts, track unused tools for pruning proposals, and record cache-aware token spend.
3. **Steer the next session:** On prompt/session start, `tokenimum` injects relevant learned facts, warns on repeated failure loops, tracks per-session context budgets, and—when opted in for API-key logins—keeps idle prompt caches warm or routes routine turns to a cheaper model.
4. **Fail open:** If `tkmd` is stopped, a network call fails, or `offline` preset is active, your coding agent continues unchanged.

---

## Features

All features live in the central registry (`tkm features list`) and can be toggled live (`tkm features on|off <name>`) or via the `Features` pane (`7`) in `tkm top`:

| Feature | Default | What it does | Sends data off machine? |
| --- | --- | --- | --- |
| `fact_injection` | `on` | Injects learned repository facts and context into prompts | No |
| `facts` | `on` | Extracts and maintains repository facts from sessions | No (unless `decisions` or `fact_extraction_model` is used) |
| `loop_guard` | `on` | Detects repeated failure loops and injects redirects | Only if `decisions` is `on` and key is configured |
| `prune` | `on` | Collects tool-usage evidence and proposes tool pruning | No |
| `decisions` | `on` | Sends redacted turn/fact digests to decision models (Cloudflare Clef by default, or OpenRouter) | **Yes** (redacted digests when key is configured; disabled in `offline` preset) |
| `session_folding` | `on` | Folds completed and idle session logs into evidence | No |
| `ledger` | `on` | Records token usage and priced session costs in SQLite | No |
| `host_claude` | `on` | Enables the Claude Code host adapter | No |
| `host_codex` | `on` | Enables the Codex host adapter | No |
| `host_agy` | `on` | Enables the Antigravity (`agy`) host adapter | No |
| `host_cursor` | `on` | Enables the Cursor host adapter | No |
| `host_kimi` | `on` | Enables the Kimi Code host adapter | No |
| `host_deepseek` | `on` | Enables the DeepSeek harness (Codewhale) host adapter | No |
| `host_opencode` | `on` | Enables the opencode host adapter | No |
| `host_pi` | `on` | Enables the Pi host adapter | No |
| `context_budget` | `off` | Tracks per-session context size (`threshold_tokens` default `100000`), writes redacted state snapshots, and steers compaction | No |
| `model_routing` | `off` | Routes routine Anthropic API-key turns (`claude-opus-5-5` → `claude-sonnet-5-5`) via `tkm proxy` | **Yes** (redacted turn digest to decision provider + proxied turn to Anthropic upstream) |
| `cache_keepalive` | `off` | Sends 1-token keep-alive pings via `tkm proxy` for idle Anthropic API-key sessions | **Yes** (re-sends session's last request to Anthropic upstream) |
| `fact_extraction_model` | `off` | Uses Cloudflare `@cf/cloudflare/clairic` for typed fact extraction from session evidence ([#47](https://github.com/datamonsterr/tokenimum/issues/47)) | **Yes** (redacted evidence to Cloudflare Workers AI) |

> [!IMPORTANT]
> **New features are off by default:** `context_budget`, `model_routing`, `cache_keepalive` and `fact_extraction_model` stay off until you turn them on. `cache_keepalive` and `model_routing` work **only for Anthropic API-key logins** (`ANTHROPIC_API_KEY` or `apiKeyHelper`) and need an explicit `tkm proxy enable claude`. Claude Pro/Max and ChatGPT subscription logins are refused, as [ADR 0054](docs/adr/0054-cache-keepalive-terms.md) requires.

> [!NOTE]
> Features that spend money or send data off the machine (`decisions`, `model_routing`, `cache_keepalive`, `fact_extraction_model`) cannot be enabled by repository-local config files (`.tokenimum.toml`, `.tokenimum.local.toml`), though any repository config may turn them **off**.

---

## Installation

### Release binaries (Linux & macOS)

The installer downloads a release archive, verifies both the archive and per-binary SHA-256 checksums, and installs `tkm`, `tkm-hook`, and `tkmd` into `~/.local/bin` (no Rust toolchain or `sudo` required):

```bash
# Linux (x86_64 / aarch64 static musl) and macOS (Intel / Apple Silicon)
curl -fsSL https://raw.githubusercontent.com/datamonsterr/tokenimum/main/install.sh | bash
```

To install a specific tag (including prereleases such as `v0.0.0`):

```bash
curl -fsSL https://raw.githubusercontent.com/datamonsterr/tokenimum/main/install.sh |
  bash -s -- --version v0.1.8
```

### Windows (WSL2)

Run in PowerShell to install into your default WSL2 distribution:

```powershell
irm https://raw.githubusercontent.com/datamonsterr/tokenimum/main/install.ps1 | iex
```

### Manual / offline archive install

Download `tokenimum-<target>.tar.gz` and its `.sha256` file from [Releases](https://github.com/datamonsterr/tokenimum/releases) (`x86_64-unknown-linux-musl`, `aarch64-unknown-linux-musl`, `x86_64-apple-darwin`, `aarch64-apple-darwin`), then:

```bash
archive=tokenimum-x86_64-unknown-linux-musl.tar.gz
sha256sum -c "$archive.sha256"
tar -xzf "$archive"
sha256sum -c SHA256SUMS
mkdir -p "$HOME/.local/bin"
install -m755 tkm tkm-hook tkmd "$HOME/.local/bin/"
export PATH="$HOME/.local/bin:$PATH"
tkm --version
```

### From source

Requires Rust `1.99.1+` (edition 2024):

```bash
cargo build --release -p tkm-cli -p tkm-hook -p tkmd --all-features --locked
install -m755 target/release/tkm target/release/tkm-hook target/release/tkmd "$HOME/.local/bin/"
```

### Updating

Stop the running `tkmd` (`systemctl --user stop tkmd.service` or `pkill -u "$(id -u)" -x tkmd`), re-run the installer into the same `--bin-dir`, then refresh integrations:

```bash
tkm init --yes
tkm doctor
tkm status
```

---

## Per-agent setup

Initialize `tokenimum` from inside your project checkout. To start completely offline (no decision-model calls):

```bash
tkm init --dry-run --preset offline
tkm init --yes --preset offline
tkm doctor
```

Target a single host with `--only <host>` (e.g. `tkm init --yes --only claude --preset offline`):

| Agent | `--only` name | Integration level | Notes |
| --- | --- | --- | --- |
| **Claude Code** | `claude` | Native hooks | Installs command hooks into `~/.claude/settings.json`; supports live injection, loop guard, and tool pruning |
| **Codex CLI** | `codex` | Native hooks | Installs into `~/.codex/hooks.json`; open `/hooks` in Codex to trust the entries; pruning stays report-only |
| **Antigravity (`agy`)** | `agy` | Native hooks | Installs into `~/.gemini/config/hooks.json`; `PostToolUse` falls back to transcript folding; pruning is report-only |
| **Cursor** | `cursor` | Native hooks | Installs into `~/.cursor/hooks.json`; missing CLI events fall back to idle-fold |
| **Kimi Code** | `kimi` | Native hooks (limited stdout) | Installs into `~/.kimi/config.toml`; facts reach Kimi via instructions block until stdout injection is supported upstream |
| **DeepSeek harness (Codewhale)** | `deepseek` | Native hooks | Installs into Codewhale hook config with idle-fold fallback |
| **opencode** | `opencode` | TypeScript plugin shim | Installs a minimal plugin in `~/.config/opencode/plugins/tokenimum.ts` forwarding to `tkm-hook` (pass `--no-shims` for `fold-only`) |
| **Pi** | `pi` | TypeScript extension shim | Installs a minimal extension in `~/.pi/agent/extensions/tokenimum.ts` forwarding to `tkm-hook` (pass `--no-shims` for `fold-only`) |

---

## Configuration

### Layers & files

Configuration resolves in 7 layers (later wins):
`Default < Preset < Global (~/.config/tokenimum/config.toml) < Repo (.tokenimum.toml) < RepoLocal (.tokenimum.local.toml) < Env < Flags`.

Local data lives in `~/.local/share/tokenimum/tokenimum.db` (SQLite) and `~/.local/share/tokenimum/errors.log` (XDG directories supported). Inspect resolved values with:

```bash
tkm config show --effective
```

### Presets

| Preset | Behavior |
| --- | --- |
| `offline` | No decision-model network calls; code evidence, deterministic rules, and pruning proposals |
| `observe` | Collects evidence and reports proposals; suppresses fact injection and uses shadow loop decisions |
| `balanced` | Default thresholds and evidence gates for facts, loop guard, and pruning |
| `aggressive` | Lower fact-confirmation threshold and allows pruning application (subject to protection rules) |

```bash
tkm config preset offline
```

### Feature toggles (`[features]`) & key settings

```bash
tkm features list
tkm features on context_budget
tkm features off context_budget
tkm config set ui.web.enabled true
```

Key settings:
- `context_budget.threshold_tokens` (`100000`), `context_budget.hysteresis_tokens` (`20000`), `context_budget.prepare_ratio` (`0.85`)
- `decide.provider` (`"cloudflare"` default, or `"openrouter"`), `decide.cloudflare.escalate_below` (`0.0`), `decide.budget_daily_usd` (`0.50`), `decide.budget_session_usd` (`0.02`)
- `proxy.port` (`7879`), `keepalive.idle_limit` (`3h`), `keepalive.max_spend_ratio` (`0.5`)
- `routing.hosts` (`[]`), `routing.pairs` (`["claude:claude-opus-5-5=claude-sonnet-5-5"]`), `routing.min_confidence` (`0.85`), `routing.timeout_ms` (`300`)

### Cloudflare credentials (optional)

By default (`decide.provider = "cloudflare"`), `tokenimum` uses Cloudflare Workers AI (`@cf/cloudflare/clef-flash`, with `@cf/cloudflare/clef` fallback on retryable errors). Missing credentials degrade cleanly to offline code-only rules.

1. Copy your **Account ID** from **Cloudflare Dashboard → Workers AI**.
2. Create an API token (**My Profile → API Tokens → Create Token**) with minimum permissions: **`Workers AI - Read`** and **`Workers AI - Edit`**.
3. Save credentials in `~/.config/tokenimum/cloudflare.env` with mode `0600`:

```bash
install -m 600 /dev/null ~/.config/tokenimum/cloudflare.env
cat <<'EOF' > ~/.config/tokenimum/cloudflare.env
CLOUDFLARE_ACCOUNT_ID=your-account-id
CLOUDFLARE_API_TOKEN=your-api-token
EOF
```

### Prompt-cache keep-alive & model routing (`tkm proxy`)

Opt-in local pass-through proxy on `127.0.0.1:7879` for **Anthropic API-key logins only** (`ANTHROPIC_API_KEY` or `apiKeyHelper`). Subscription/OAuth logins are explicitly refused per [ADR 0054](docs/adr/0054-cache-keepalive-terms.md).

```bash
tkm proxy enable claude
tkm features on cache_keepalive
tkm proxy status
```

---

## TUI (`tkm top`) & web dashboard

Run the interactive terminal monitor (7 panes: `Sessions`, `Decisions`, `Spend`, `Savings`, `Facts`, `Redirects`, `Features`; press `q` to quit, `Space` in `Features` to toggle):

```bash
tkm top
```

![tkm top terminal monitor](docs/images/tui-top.svg)

Enable the local token-authenticated web dashboard (`127.0.0.1:7878`), restart `tkmd`, and print/open the URL:

```bash
tkm config set ui.web.enabled true
tkm dashboard
```

![tokenimum web dashboard](docs/images/web-dashboard.svg)

---

## Privacy: what leaves the machine

- **`offline` preset:** **Nothing** leaves the machine. All session folding, fact extraction, loop detection, and pruning run locally in SQLite.
- **Decision models & Clairic (`decisions`, `fact_extraction_model`):** When enabled and credentials are present, `tokenimum` sends only **redacted, size-bounded digests** (`<= 16 KiB` for decisions, `<= 4 KiB` for model routing) to Cloudflare Workers AI (Zero Data Retention) or OpenRouter. Secrets, `.env` contents, credentials, and paths outside the repository are stripped by `tkm_decide::redact::Redactor` before any request is sent.
- **Pass-through proxy (`cache_keepalive`, `model_routing`):** Only for explicitly opted-in Anthropic API-key sessions (`tkm proxy enable claude`). Requests are forwarded to `proxy.anthropic.upstream` (`https://api.anthropic.com`). Subscription/OAuth traffic is never proxied or rewritten.
- **Local auditability:** Every action is recorded in SQLite (`tkm why last`, `tkm export`).

---

## Benchmarks

### Agent benchmark: features off vs on ([#43](https://github.com/datamonsterr/tokenimum/issues/43))

Two sandboxed runs on subscription/plan logins (`cache_keepalive` and `model_routing` are N/A per [ADR 0054](docs/adr/0054-cache-keepalive-terms.md)). Full reports, per-task tables, and raw CSVs: [docs/benchmarks](docs/benchmarks/README.md).

| Harness | Model & `tkm` | Tasks & cells | `context_budget` threshold | Compactions (`cb` arm) | Hidden pass (`off` vs `cb`) | Valid pass (`off` vs `cb`) | Token ratio vs `off` (geo-mean) |
| --- | --- | --- | --- | --- | --- | --- | --- |
| **Antigravity (`agy` 1.5.21)** | `gemini-4-hydrogen-high`, `v0.1.4` | 8 main tasks, 72 cells (`off`, `cb`, `all`) | 100k (default) | 0 / 24 cells (no host compaction) | 24/24 vs 24/24 | 24/24 vs 23/24 (1 leak-scan FP) | 0.934 (`cb`), 0.936 (`all`) |
| **Codex CLI 0.172.0** | `gpt-6.2-sol`, `v0.1.6` | 4 context-heavy tasks, 24 cells (`off`, `cb`) | 35k (100k never triggers; peaks 39–71k) | 1.42/cell (12/12 cells) | 9/12 vs 9/12 | 9/12 vs 8/12 (1 port-9229 cross-cell leak) | 0.577 (`cb`) |

- On **agy**, `context_budget` did not lower pass rate, and token differences (−39% to +31% per task) are within run-to-run noise at `n = 3`.
- On **Codex**, per-call context stays ~20–60k, so the 100k default is inert; lowering the limit to 35k cut total tokens by ~42% median (0.577 geo-mean) without hurting pass rate.
- However, the Codex saving came from Codex's own compaction at `model_auto_compact_token_limit = 35000`; re-injection reached the agent in 0/12 cells with v0.1.6 (#77), was fixed in v0.1.7/v0.1.8, and the proof cells now re-inject on every compaction.
- New features stay **off by default**; the 35k Codex limit stays off for real sessions.

### Decision models: Cloudflare Clef vs OpenRouter Jev

Measured on `fixtures/bench/sessions` (`n = 50` synthetic 1-turn sessions, 0% error rate across all three models; full report in [docs/reports/decisions-clef-vs-jev.md](docs/reports/decisions-clef-vs-jev.md)):

| Model | Threshold | Accuracy | Cost / 1k decisions | p50 latency | p95 latency |
| --- | --- | --- | --- | --- | --- |
| `@cf/cloudflare/clef-flash` (default) | `0.85` | 48.0% (24/50) | **$0.018200** | **172 ms** | 652 ms |
| `@cf/cloudflare/clef` | `0.85` | 48.0% (24/50) | $0.114946 | 254 ms | 562 ms |
| `typesafe/jev-1.14-20261014` (OpenRouter) | `0.85` | 48.0% (24/50) | $0.023979 | 724 ms | 773 ms |

> [!IMPORTANT]
> **Honest note on synthetic fixtures:** `fixtures/bench/sessions` are 1-turn synthetic fixtures without actual failure loops in the digest, so all three models score 48.0% (`TP=0, TN=24`) at `t_stuck = 0.85`. `clef-flash` is the default because it is **24% cheaper** and **4.2x faster at p50** than `jev-1.14`.

### Hook & daemon overhead

From the [main-branch benchmark run](https://github.com/datamonsterr/tokenimum/actions/runs/41000421547) (`16ca349`, Linux XL runner):
- **Native hook → daemon round trip:** p50 **1.609 ms**, p99 **1.880 ms** (500 runs, decisions disabled)
- **opencode shim round trip:** p50 **7.702 ms**, p99 **9.833 ms**
- **Pi shim round trip:** p50 **6.464 ms**, p99 **7.668 ms**
- **Daemon tool-event handling:** **2.916–12.932 µs** (Criterion)

Run the offline synthetic decision bench locally anytime:

```bash
tkm replay --bench fixtures/bench
```

---

## Comparison with related tools

| Tool | Primary focus | Approach | Hosts |
| --- | --- | --- | --- |
| **tokenimum** | Cross-session learning, loop guard, pruning, context budget, keep-alive proxy & routing | Rust daemon + fast hooks + SQLite + optional Clef/Clairic decisions | 8 hosts (Claude, Codex, agy, Cursor, Kimi, Codewhale, opencode, Pi) |
| **[microsoft/TokenEconomizer](https://github.com/microsoft/TokenEconomizer)** *(accessed 2026-12-02)* | Experience-driven cost control (micro-skills, tool pruning, failure-loop guard) | Python hooks + `claude -p` judge; reported 18.4%–30.9% cost reduction on SWE-bench | Claude Code, Codex, Copilot CLI, Pi |
| **[ccusage](https://github.com/ryoppippi/ccusage)** *(accessed 2026-12-02)* | Local token usage & cost reporting (daily/weekly/monthly/5h blocks) | Node/Bun CLI reading local agent logs | Claude Code and other agent CLIs |
| **[Claude Code `/cost` & auto-compact](https://code.claude.com/docs/en/costs)** *(accessed 2026-12-02)* | Built-in session cost readout and automatic history summarization near context limit | Built into Claude Code; default auto-compact triggers near full context window | Claude Code only |
| **[rtk-ai/rtk](https://github.com/rtk-ai/rtk)** *(accessed 2026-12-02)* | Shell command output compression (60%–90% output reduction) | Deterministic Rust CLI proxy rewriting noisy command output | Shell-level across coding agents (orthogonal to `tokenimum`) |

---

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md) for development rules, CI-only checks, unsafe-code/dependency policies, and [docs/verified/readme-commands.md](docs/verified/readme-commands.md) for the verified command log.

---

## License

[Apache-2.0](LICENSE). See [NOTICE](NOTICE) for attribution, including the `microsoft/TokenEconomizer` design origin.

---

## Star history

<a href="https://www.star-history.com/#datamonsterr/tokenimum&Date">
  <img src="https://api.star-history.com/svg?repos=datamonsterr/tokenimum&type=Date" alt="Star History Chart" />
</a>
