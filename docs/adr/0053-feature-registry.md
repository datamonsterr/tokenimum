# ADR 0053: Feature registry and live toggles

Status: accepted 2026-12-01.

## Context

Tokenimum exposes per-mechanism switches (`facts.enabled`, `inject.enabled`, `loop.mode`, `prune.mode`, `decide.enabled`, `ledger.enabled`, `hosts.<h>.enabled`), while session-log folding had no dedicated switch and upcoming features (`context_budget`, `model_routing`, `cache_keepalive`) need a uniform way to be discovered, toggled, and rolled out disabled by default. In addition, `tkmd` resolved `Settings` once at session start, so toggling a feature mid-session required restarting the daemon or starting a new session.

## Decision

1. **Central registry (`tkm-config::features`).** A static `FEATURES` slice defines every feature with a snake-case `name`, `config_key` (`features.<name>`), `description`, `default` (`bool`), and `repo_can_enable` (`bool`). Each feature is registered in `tkm-config::config`'s key registry as `Kind::Bool` so `tkm config get/set/explain`, validation, and seven-layer precedence (`Default < Preset < Global < Repo < RepoLocal < Env < Flags`) work uniformly.
2. **Master-gate semantics.** `features.<name>` is ANDed with any existing feature-specific setting (`inject.enabled`, `facts.enabled`, `loop.mode`, `prune.mode`, `decide.enabled`, `ledger.enabled`, `hosts.<h>.enabled`). Existing features default to `true`; new features (`context_budget`, `model_routing`, `cache_keepalive`) default to `false`.
3. **Repository trust boundary.** Features that spend money or send data off the machine (`decisions`, `model_routing`, `cache_keepalive`) set `repo_can_enable = false`. Repository layers (`.tokenimum.toml`, `.tokenimum.local.toml`) may always turn any feature OFF, but cannot turn restricted features ON.
4. **Live reload in `tkmd`.** `FileSettings` caches per-repository `Settings` keyed on config file metadata (existence, mtime, length) for global, repository, repository-local, and pricing files. Prompt handlers refresh settings via `live_settings_for`, so a toggle takes effect from the next prompt/turn; folding (`fold_live_session`) and maintenance (`reprobe_models`) refresh settings on their next job; the synchronous `tool_done` hot path deliberately avoids `stat` calls and uses the current turn's snapshot.
5. **CLI and TUI.** `tkm features list [--json]`, `tkm features on <name> [--repo|--local]`, and `tkm features off <name> [--repo|--local]` inspect and edit `[features]` using `ConfigFile`. `tkm top` adds a `Features` pane (`7`) where `Space` or `t` toggles the selected feature in the global config.

## Consequences

- Future features (#40, #41, #42) register in one static table (`FEATURES`) and automatically appear in `tkm config`, `tkm features`, and `tkm top`.
- Feature toggles take effect on the next hook event without restarting `tkmd`.
- Untrusted repositories cannot enable paid or off-machine features, preserving ADR 0012's trust model.
