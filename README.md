# tokenimum

**Help coding agents remember your project and waste fewer tokens.**

[Install](#installation) · [Use it in a project](#use-it-in-a-project) ·
[Update](#updating) · [Benchmarks](#benchmarks) · [Contributing](CONTRIBUTING.md)

## What is tokenimum?

tokenimum is a local tool that helps coding agents reuse what they learn about your project.
It saves useful facts from coding sessions and brings them into later sessions. It also detects
repeated failure loops and proposes removing tools the project does not use. For example,
an agent can learn that this repository needs `python -m pytest` instead
of `pytest`, rather than rediscovering the same fix each session.

This is an early preview. The CLI, daemon, eight host adapters, and offline tests are implemented;
real-world token savings and live decision-model quality have not yet been established.
See the [implementation status and known gaps](docs/spec-conformance.md).

## How does it work?

![A coding session sends events through hooks and shims to a local daemon, which learns repository facts and helps the next session. OpenRouter judgments are optional.](docs/images/how-tokenimum-works.png)

1. **Observe a session.** A host hook or shim sends events through `tkm-hook` to the local
   daemon, `tkmd`. The daemon tracks tool calls and reads supported session logs.
2. **Learn about the repository.** Completed and idle sessions are folded into evidence:
   useful commands, repository facts, recurring failures, and tool usage. SQLite stores this
   state locally, with facts scoped to the repository.
3. **Help the next session.** tokenimum supplies relevant facts, detects failure loops, and
   proposes tool pruning. Available actions depend on the host and preset. New repositories
   need session evidence before there is anything useful to reuse.
4. **Inspect the result.** Use `tkm` to see status, facts, decisions, and the evidence behind
   an action. The terminal monitor shows activity as it happens.

Optional decision requests judge small questions using redacted digests. By default
(`decide.provider = "cloudflare"`), tokenimum uses Cloudflare Workers AI System One models
(`@cf/cloudflare/clef-flash` with confidence-gated escalation to `@cf/cloudflare/clef`).
OpenRouter (`decide.provider = "openrouter"`) remains available as an optional provider. The
`offline` preset disables these requests and keeps code-based evidence and deterministic
rules. Offline mode applies to tokenimum; your coding agent still uses its own model service.

### Supported coding agents

| Agent | Integration |
| --- | --- |
| Claude Code | Native hooks |
| Codex | Native hooks |
| Antigravity (`agy`) | Native hooks |
| Cursor | Native hooks |
| Kimi Code | Native hooks; event output capabilities vary |
| DeepSeek harness (Codewhale) | Native hooks |
| opencode | TypeScript plugin shim |
| Pi | TypeScript extension shim |

Host capabilities differ; native hooks do not imply that every host supports every action.
With shims disabled, opencode and Pi use session-log folding and instructions instead of live
interception. See [host verification](docs/verified/e5b-hosts.md) and
[opencode/Pi integration details](docs/verified/opencode-pi.md).

## Prerequisites

- At least one supported coding agent, installed and initialized under your user account.
- A project checkout. Run repository-specific commands from inside that project.
- Optional: Cloudflare Workers AI credentials (`CLOUDFLARE_ACCOUNT_ID` and `CLOUDFLARE_API_TOKEN`
  in `~/.config/tokenimum/cloudflare.env`, mode `0600`) or an `OPENROUTER_API_KEY` for
  model-assisted decisions. Start offline without a key.

#### Setting up Cloudflare Workers AI credentials

1. In the Cloudflare dashboard, open **Workers AI** and copy your **Account ID**.
2. Create an API token (**My Profile → API Tokens → Create Token**). You can use the
   **Workers AI** template, or a custom token with the minimum permissions:
   `Workers AI - Read` and `Workers AI - Edit`.
3. Save both values in `~/.config/tokenimum/cloudflare.env` with mode `0600`:

   ```bash
   install -m 600 /dev/null ~/.config/tokenimum/cloudflare.env
   cat <<'EOF' > ~/.config/tokenimum/cloudflare.env
   CLOUDFLARE_ACCOUNT_ID=your-account-id
   CLOUDFLARE_API_TOKEN=your-api-token
   EOF
   ```

   Environment variables (`CLOUDFLARE_ACCOUNT_ID`, `CLOUDFLARE_API_TOKEN`) override the file.
   To use OpenRouter instead, set `decide.provider = "openrouter"` in `~/.config/tokenimum/config.toml`.

The daemon uses a user service when available and can fall back to a detached process.
It does not require root.

## Installation

The installer downloads a release, verifies its archive and binary SHA-256 checksums, and installs
`tkm`, `tkm-hook`, and `tkmd` into `~/.local/bin`. No Rust toolchain, system musl, or `sudo` is needed.
It requires Bash, `tar`, and either `sha256sum` or `shasum`. Windows installs into WSL2.

For a public repository, install the latest stable release with:

```bash
# Linux
curl -fsSL https://raw.githubusercontent.com/datamonsterr/tokenimum/main/install.sh | bash
# macOS
curl -fsSL https://raw.githubusercontent.com/datamonsterr/tokenimum/main/install.sh | bash
```

```powershell
# Windows (WSL2)
irm https://raw.githubusercontent.com/datamonsterr/tokenimum/main/install.ps1 | iex
```

The existing `v0.0.0`
preview contains Linux assets only. macOS assets require a new release.

### Platform support

| Machine | Installer / release archive | Notes |
| --- | --- | --- |
| Linux, Intel/AMD 64-bit (`x86_64`) | Supported | Static musl binaries; works across glibc and musl distributions |
| Linux, ARM64 (`aarch64` / `arm64`) | Supported | Same installer; selects the ARM64 archive automatically |
| macOS, Intel or Apple Silicon | Native archive | Selects the matching macOS archive |
| Windows with WSL2, x86_64 or ARM64 | PowerShell installer | Install and run your coding agent inside the same WSL2 distribution |
| Native Windows, 32-bit Linux, other architectures | No release archive | Use a supported Linux environment |

### Install with GitHub CLI

Install the [GitHub CLI](https://cli.github.com/) and run `gh auth login` once with an account
that has repository access. Then run in Bash:

```bash
set -o pipefail
gh api -H 'Accept: application/vnd.github.raw+json' \
  'repos/datamonsterr/tokenimum/contents/install.sh?ref=main' |
  bash -s -- --method gh --version v0.0.0
```

The current release, `v0.0.0`, is a **preview**. Select it explicitly: GitHub's `latest` endpoint
only selects stable releases, and none is published yet.

For Windows, authenticate `gh` on Windows to fetch the PowerShell script and also authenticate
`gh` **inside WSL** for the release assets. Run this in PowerShell (replace the version once a
new release is available):

```powershell
& ([scriptblock]::Create((gh api -H 'Accept: application/vnd.github.raw+json' 'repos/datamonsterr/tokenimum/contents/install.ps1?ref=main' | Out-String))) -Version v0.0.0 -Method gh
```

Alternatively, set `GH_TOKEN` and install `jq` inside WSL and use `-Method curl`. The script
requires a working default WSL2 distribution; run `wsl --install` if needed. Run the installed
binaries and coding agent in that distribution.

Make the commands available in this terminal:

```bash
export PATH="$HOME/.local/bin:$PATH"
tkm --version
```

Add that `export` line to `~/.bashrc` (Bash) or `~/.zshrc` (Zsh) for future terminals.
Then [initialize tokenimum in your project](#use-it-in-a-project).

### Install with curl

To install the preview with curl, run

```bash
set -o pipefail
curl -fsSL https://raw.githubusercontent.com/datamonsterr/tokenimum/main/install.sh |
  bash -s -- --method curl --version v0.0.0
```

To use the authenticated API, install `jq` and export `GH_TOKEN` with read access to this repository.

```bash
set -o pipefail
curl -fsSL -H "Authorization: Bearer ${GH_TOKEN:?Export GH_TOKEN first}" \
  -H 'Accept: application/vnd.github.raw+json' \
  'https://api.github.com/repos/datamonsterr/tokenimum/contents/install.sh?ref=main' |
  bash -s -- --method curl --version v0.0.0
```

Both download methods support `--bin-dir /absolute/path` and `--version TAG`. For example,
append `--bin-dir "$HOME/bin"` to install elsewhere, and put that directory on `PATH`.
The installer prints its next steps and does not edit your shell files or agent configuration.
You can also download and inspect [install.sh](install.sh) before running `bash install.sh --help`.

### Install from release assets (manual or offline)

Download the matching archive **and** its adjacent `.sha256` file from
[Releases](https://github.com/datamonsterr/tokenimum/releases) and copy
these files to another machine with the same OS and architecture; the destination needs no network.

| Platform | Archive |
| --- | --- |
| Linux x86_64 | `tokenimum-x86_64-unknown-linux-musl.tar.gz` |
| Linux ARM64 | `tokenimum-aarch64-unknown-linux-musl.tar.gz` |
| macOS Intel | `tokenimum-x86_64-apple-darwin.tar.gz` |
| macOS Apple Silicon | `tokenimum-aarch64-apple-darwin.tar.gz` |

In a new directory containing those two files, set `archive` to your filename, then run:

```bash
set -e
archive=tokenimum-x86_64-unknown-linux-musl.tar.gz
sha256sum -c "$archive.sha256"
tar -xzf "$archive"
sha256sum -c SHA256SUMS
mkdir -p "$HOME/.local/bin"
install -m755 tkm tkm-hook tkmd "$HOME/.local/bin/"
export PATH="$HOME/.local/bin:$PATH"
tkm --version
```

If you also copied `install.sh`, you can replace those steps with
`bash install.sh --archive "$PWD/tokenimum-x86_64-unknown-linux-musl.tar.gz"`
(use the ARM64 filename on ARM64); it verifies and installs without downloading.
For updates, stop the daemon first as described below. For build provenance and publication
details, see the [release guide](docs/release.md).

### Updating

1. Finish active coding sessions and stop the daemon. With a systemd user service, run
   `systemctl --user stop tkmd.service`. If `init` reported a detached process instead (for
   example, without systemd), run `pkill -u "$(id -u)" -x tkmd`; exit code 1 means none was running.
2. Re-run your installation command with the desired `--version TAG`, using the **same bin
   directory**. Choose a published tag from [Releases](https://github.com/datamonsterr/tokenimum/releases).
   Once stable releases exist, `--version latest` selects the newest stable release. Previews
   always need an explicit tag. Manual/offline users repeat the release-asset steps with the new files.
3. From your project, refresh integrations and start the daemon with your existing preset:

   ```bash
   tkm init --yes
   tkm doctor
   tkm status
   ```

   Reuse your original `--only`, `--home`, or `--no-shims` options if you customized initialization.
   Restart your coding agent after these checks.

Updates replace all three executables. They keep your configuration and local database; you do
not need to uninstall first. Read release notes for migration requirements and back up local data
before an upgrade. There is no `tkm update` command or automatic updater. `tkm --version` reports
the CLI version; `tkm doctor` checks daemon health after restart.

## Use it in a project

Open a terminal inside your project checkout. Preview the changes, then install using the
offline preset:

```bash
tkm init --dry-run --preset offline
tkm init --yes --preset offline
tkm doctor
tkm status
```

`init` detects agent homes and shows which configuration files it will change. It installs the
selected integrations and daemon service. Restart your coding agent after installation, then
work normally in the project. `doctor` checks daemon and integration health; a failed check
includes a diagnostic to investigate.

To select one agent, use its short name. For example, for an initialized Claude Code home:

```bash
tkm init --yes --only claude --preset offline
```

Other names are `codex`, `agy`, `cursor`, `kimi`, `deepseek`, `opencode`, and `pi`.
Use `tkm init --help` for custom agent homes and other installation options.

### Inspect what it learned

```bash
tkm status
tkm facts --brief
tkm prune
tkm config show --effective
tkm export > tokenimum-state.json
```

These commands report the current repository. A fresh installation may have no facts,
proposals, or actions yet. `export` omits stored argument/output digests by default.

After an action has been recorded, inspect its evidence:

```bash
tkm why last
```

If no action exists yet, this prints `no actions recorded yet` and exits 0. An unknown event ID exits 1.

For a live view, run this in an interactive terminal; press `q` to quit:

```bash
tkm top
```

### Choose a preset

| Preset | Behavior |
| --- | --- |
| `offline` | No decision-model requests; code evidence, deterministic rules, pruning proposals |
| `observe` | Collect evidence and report proposals; suppress fact injection and use shadow loop decisions |
| `balanced` | Default thresholds and evidence gates for facts, loop handling, and pruning |
| `aggressive` | Lower fact-confirmation threshold and allow pruning application, subject to protection rules |

To change the global preset:

```bash
tkm config preset offline
```

### Context budget

When enabled (`tkm features on context_budget`), `tkmd` tracks each session's latest context size (`input + cache_read + cache_write` tokens) and displays it in `tkm status` and `tkm top`. When a session crosses `context_budget.threshold_tokens`, `tkmd` writes a redacted Markdown + JSON state snapshot under `<data_dir>/context-state/`, steers the agent to update it and compact (or restart-with-state for orchestrator runs), and re-injects the state summary after compaction.

| Key | Default | Description |
| --- | --- | --- |
| `features.context_budget` | `false` | Enable per-session context budget tracking and steering (live toggleable). |
| `context_budget.threshold_tokens` | `100000` | Context token threshold before writing a state file and steering compaction. |
| `context_budget.hysteresis_tokens` | `20000` | Token drop below threshold required to re-arm crossing detection. |
| `context_budget.prepare_ratio` | `0.85` | Fraction of `threshold_tokens` at which hosts with native auto-compaction steer preparation. |

For model-assisted decisions, run interactive setup and choose a key source, then select
`balanced`. Setup can read `OPENROUTER_API_KEY`, reuse a key file, or accept hidden key entry.
Model actions require their configured evidence and calibration gates; adding a key does not
immediately authorize every action. Neither `observe` nor `balanced` is an offline preset.

Release archives build `tkmd` with the `web` feature, but the dashboard stays off until you
enable it, then restart the daemon so it reads the new value:

```bash
tkm config set ui.web.enabled true
```

`tkm dashboard` then prints the local URL. If it still fails, its message names the one thing
that is missing: the configuration flag, a daemon restart, or a `tkmd` built without `web`.

### Configuration and local data

On Linux, defaults are:

| Location | Purpose |
| --- | --- |
| `~/.config/tokenimum/config.toml` | User configuration |
| `.tokenimum.toml` in your project | Shared project configuration |
| `.tokenimum.local.toml` in your project | Local project overrides |
| `~/.local/share/tokenimum/tokenimum.db` | SQLite evidence and session state |
| `~/.local/share/tokenimum/errors.log` | Error log |

XDG directory overrides are supported. Configuration layers run from defaults and presets to
user, project, local-project, environment, and invocation flags. Some settings are restricted
at project scope. `tkm config show --effective` shows the resolved values and their sources.

Use `tkm features list` (or the `Features` pane in `tkm top`) to inspect and toggle `[features]`
gates (`tkm features on|off <name> [--repo|--local]`):

| Key | Default | Repo can enable | Purpose |
| --- | --- | --- | --- |
| `features.fact_injection` | `true` | yes | Inject learned facts and context into prompts |
| `features.facts` | `true` | yes | Learn and update repository facts |
| `features.loop_guard` | `true` | yes | Detect failure loops and inject redirects |
| `features.prune` | `true` | yes | Collect tool evidence and propose pruning |
| `features.decisions` | `true` | no | Send redacted digests to OpenRouter models |
| `features.session_folding` | `true` | yes | Fold completed and idle session logs |
| `features.ledger` | `true` | yes | Record token usage and priced costs |
| `features.host_<name>` | `true` | yes | Enable each host (`claude`, `codex`, `agy`, `cursor`, `kimi`, `deepseek`, `opencode`, `pi`) |
| `features.context_budget` | `false` | yes | Per-session context budgets (wired by #41) |
| `features.model_routing` | `false` | no | Model tier routing (wired by #42) |
| `features.cache_keepalive` | `false` | no | Cache keep-alive pings (wired by #40) |
| `features.fact_extraction_model` | `false` | no | Extract repository facts from redacted evidence via Clairic (`decide.cloudflare.clairic_model`) |

### Prompt-cache keep-alive (`tkm proxy`)

`tkmd` includes an optional local pass-through proxy on `127.0.0.1` (`proxy.port`, default `7879`)
for **Anthropic API-key logins only** (`ANTHROPIC_API_KEY` + `ANTHROPIC_BASE_URL`), disabled by
default. See [ADR 0054](docs/adr/0054-cache-keepalive-terms.md) for terms, policy, and cost
estimates.

Opt in for Claude Code (requires an API-key login via `ANTHROPIC_API_KEY` in env or
`~/.claude/settings.json` `env`, or `apiKeyHelper` in `settings.json`; `tkm proxy enable claude`
refuses otherwise per [ADR 0054](docs/adr/0054-cache-keepalive-terms.md)):

```bash
tkm proxy enable claude          # sets keepalive.hosts and env.ANTHROPIC_BASE_URL in ~/.claude/settings.json
tkm features on cache_keepalive   # enables keep-alive pings (tkmd starts the proxy live)
tkm proxy status                  # inspect per-session keep-alive state, pings, and savings
```

To revert:

```bash
tkm proxy disable claude          # removes ANTHROPIC_BASE_URL and keepalive.hosts (also reverted by tkm uninstall)
```

Risks and refusals:
- **Daemon dependency:** While `ANTHROPIC_BASE_URL` points at `127.0.0.1:<port>`, Claude Code
  requires `tkmd` to be running; stopping `tkmd` will cause API requests to fail until `tkmd` is
  restarted or `tkm proxy disable claude` is run.
- **Subscription/OAuth logins refused:** Claude.ai OAuth credentials must not be intermediated
  ([ADR 0054](docs/adr/0054-cache-keepalive-terms.md)). `tkm proxy enable claude` refuses without
  `ANTHROPIC_API_KEY` or `apiKeyHelper`. If an `Authorization: Bearer ...` request still reaches
  the proxy, `tkmd` passes it through without caching or pinging, logs a warning, and flags
  `subscription login detected: run tkm proxy disable claude` in `tkm proxy status`.
- **Extended thinking skipped:** Requests with `thinking.type` `"enabled"` or `"adaptive"` are
  skipped because changing thinking parameters invalidates the prompt cache.
- **Configuration keys:** `proxy.port` (`7879`), `proxy.anthropic.upstream`
  (`https://api.anthropic.com`), `keepalive.hosts` (`[]`, restricted from repo configs),
  `keepalive.idle_limit` (`3h`), `keepalive.margin` (`30s`), and
  `keepalive.max_spend_ratio` (`0.5`).

### Model routing (`features.model_routing`)

When `features.model_routing` is enabled alongside `tkm proxy enable claude`, `tkmd` can route
routine Anthropic API-key turns to a cheaper model (default `claude-opus-5-5` -> `claude-sonnet-5-5`)
using Clef (`tkm-decide`) on a redacted turn digest:

```bash
tkm proxy enable claude                   # requires ANTHROPIC_API_KEY or apiKeyHelper (ADR 0054)
tkm config set routing.hosts '["claude"]' # explicit per-harness opt-in (restricted from repo configs)
tkm features on model_routing             # enable live in tkmd
tkm status                                # view routed turns and net estimated savings
```

- **Conservative & cache-aware:** Refuses OAuth/Bearer logins, unknown models, `routing.always_strong`
  roles (`orchestrator`, `conductor`, `pr-reviewer`, `planner`, `reviewer`, `plan_mode`,
  `first_turn`), low-confidence/timed-out decisions (`< routing.min_confidence`, default `0.85`,
  timeout `300` ms), and any turn where the cheap-model prompt-cache write exceeds the expected
  saving. Once downgraded, sticky routing keeps consecutive routine turns on the cheap model.
- **Configuration keys:** `routing.hosts` (`[]`, restricted), `routing.pairs`
  (`["claude:claude-opus-5-5=claude-sonnet-5-5"]`, restricted), `routing.min_confidence` (`0.85`),
  `routing.timeout_ms` (`300`), and `routing.always_strong`. See [ADR 0057](docs/adr/0057-model-routing.md).

Session state stays on your machine. If you enable decision models, tokenimum sends redacted
summaries to OpenRouter. Review [data handling](SPEC.md#84-request-rules) before enabling them.
superorchestrator and otherskill integrations are optional and activated when detected.

### Uninstall integrations

Stop the `tkmd` user service or detached process first. A running detached daemon prevents
complete removal; the CLI reports how to stop it. Preview removal, then remove tokenimum-owned
integration entries:

```bash
tkm uninstall --dry-run
tkm uninstall
```

See `tkm uninstall --help` to limit removal to one host.

## Benchmarks

The [main-branch benchmark run from October 30, 2026](https://github.com/datamonsterr/tokenimum/actions/runs/41000421547)
measured the following at commit `16ca349` on the former Namespace Linux XL runner:

| Measurement | Result | Method |
| --- | --- | --- |
| Native hook → daemon round trip | p50 **1.609 ms**, p99 **1.880 ms** | 500 runs after 20 warmups; recorded Claude tool event; decisions disabled |
| opencode shim round trip | p50 **7.702 ms**, p99 **9.833 ms** | Bun shim benchmark against a running daemon |
| Pi shim round trip | p50 **6.464 ms**, p99 **7.668 ms** | Bun shim benchmark against a running daemon |
| Daemon tool-event handling | **2.916–12.932 µs** | Three Criterion cases; excludes process startup |
| Fold a Claude fixture session | **8.417 ms** | Criterion; synthetic fixture data |
| Render a terminal-monitor pane | **0.086–0.398 ms** | Six Criterion cases |

These measure overhead on one runner, not token savings or live model latency. Results vary
by hardware, session size, and host. CI enforces native-hook p50 below 3 ms and p99 below 10 ms,
plus per-operation budgets and a 20% regression gate when a main baseline is available.

Run the deterministic decision benchmark from this repository checkout, without an API key:

```bash
tkm replay --bench fixtures/bench
```

The committed [decision report](docs/reports/m0-decision-bench.md) uses **synthetic model
responses**. Its agreement, latency, and costs validate benchmark plumbing; they do not measure
production models. No representative end-to-end token-saving percentage is available yet.
The [replay benchmark plan](docs/plan/replay-benchmark.md) describes the controlled comparison.

For performance reproduction, use the repository's
[Bench workflow](.github/workflows/bench.yml). Contributor builds, tests, and benchmarks run
in GitHub Actions under the [contribution rules](CONTRIBUTING.md).

## Development and reference

- [Specification](SPEC.md) and [architecture decisions](docs/adr/)
- [Implementation status](docs/spec-conformance.md) and [delivery plan](docs/plan/EPICS.md)
- [README verification record](docs/verified/readme.md)
- `crates/tkm-cli`, `crates/tkm-hook`, `crates/tkmd`: CLI, hook client, daemon
- `crates/tkm-core`, `crates/tkm-store`, `crates/tkm-hosts`: policies, storage, host adapters
- `fixtures/`, `scripts/`: offline fixtures and validation tools

## License

[Apache-2.0](LICENSE). See [NOTICE](NOTICE) for attribution, including the
microsoft/TokenEconomizer design origin.
