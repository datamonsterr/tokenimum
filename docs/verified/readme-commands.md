# Verified README Commands

Date: 2026-12-02  
Binaries: release build of `tkm`, `tkm-hook`, `tkmd` (`0.1.0`) built from this branch into `/media/storage/cache/cargo-target/tkm-44/release`.  
Environment: isolated temporary directory (`TMPDIR=/tmp`, fresh `HOME`, `XDG_CONFIG_HOME`, `XDG_DATA_HOME`, `XDG_STATE_HOME`, `XDG_RUNTIME_DIR`), empty git repository, stubbed `systemctl` so the detached daemon path is exercised without touching the host's user services, real `~/.config/tokenimum`, `~/.claude`, `~/.codex`, or running `tkmd`.

## Commands Run and Verified

| Command | Exit | Trimmed Output |
| --- | --- | --- |
| `tkm --version` | 0 | `tkm 0.1.0` |
| `tkm --help` | 0 | `Keep coding agents cheaper across repeat repositories` + subcommand list |
| `tkm init --help` | 0 | `Install tokenimum hooks, skills, and daemon service` + flags |
| `tkm init --dry-run --preset offline` | 0 | `Installation plan:` listing detected host homes and target files |
| `tkm init --yes --preset offline` | 0 | Installs hooks/skills/service, starts isolated `tkmd`, runs `doctor` checks |
| `tkm init --yes --only claude --preset offline` | 0 | `ok claude install: ...` and `ok daemon: running (protocol 1)` |
| `tkm doctor` | 0 | `ok daemon: running (protocol 1)`, `ok socket: ...`, `ok database: ...`, per-host checks |
| `tkm status` | 0 | `Daemon: running; version 0.1.0; uptime 1s`, `Preset: offline`, per-harness status |
| `tkm features list` | 0 | Lists all 17 registered features with current state (`on`/`off`), source, default, description |
| `tkm features on context_budget` | 0 | Enables `features.context_budget` in user config |
| `tkm features off context_budget` | 0 | Disables `features.context_budget` in user config |
| `tkm facts --brief` | 0 | Empty in fresh repository |
| `tkm why last` | 0 | `tkm why: no actions recorded yet` |
| `tkm prune` | 0 | `Readiness is based on unused counts only.` |
| `tkm config preset offline` | 0 | Sets global preset to `offline` |
| `tkm config set ui.web.enabled true` | 0 | Enables the local web dashboard in user config |
| `tkm config show --effective` | 0 | Prints resolved config keys and their source layers (`Default`, `Preset`, `Global`, etc.) |
| `tkm export > tokenimum-state.json` | 0 | Valid JSON state export |
| `tkm proxy status` | 0 | `Proxy: http://127.0.0.1:7879 (tkmd: running)`, `features.cache_keepalive: off` |
| `tkm dashboard --no-open` | 0 | Prints `http://127.0.0.1:7878/#token=<64-hex>` |
| `tkm replay --bench fixtures/bench` | 0 | Prints M0 synthetic decision bench markdown table (`48/50` agreement, `50/50` fact filter) |
| `tkm top` | 0 | Interactive ratatui TUI rendered in PTY and exited cleanly with `q` |
| `tkm uninstall --dry-run` | 0 | Lists integration files and service to remove |
| `tkm uninstall` | 0 | Removes tokenimum-owned integration entries after daemon stop |

Automated runner: `TMPDIR=/tmp python3 scripts/verify_readme.py --bin-dir /media/storage/cache/cargo-target/tkm-44/release` (24 checks passed).

## Commands Not Run Locally (Explicit Reasons)

| Command | Reason Not Run |
| --- | --- |
| `curl -fsSL https://raw.githubusercontent.com/datamonsterr/tokenimum/main/install.sh \| bash` | Needs network access and published `v0.1.0` GitHub Release (covered in CI `installer` job against `v0.0.0` and offline archive tests) |
| `irm https://raw.githubusercontent.com/datamonsterr/tokenimum/main/install.ps1 \| iex` | Needs Windows + WSL2 + network (syntax/logic tested in CI `installer-platforms`) |
| `tkm proxy enable claude` | Needs `ANTHROPIC_API_KEY` or `apiKeyHelper` in `~/.claude/settings.json` (covered by unit/integration tests; refuses when absent per ADR 0054) |
| `tkm models probe` / live `tkm replay --bench --record` | Needs Cloudflare Workers AI (`CLOUDFLARE_ACCOUNT_ID`, `CLOUDFLARE_API_TOKEN`) or `OPENROUTER_API_KEY` and network |
