# Per-host context compaction and orchestrator verification

Verified 2026-12-02 against official documentation and local CLI surfaces (`superorchestrator`).

## Per-host compaction capabilities

| Host | Context usage source | Live injection channel | Agent-triggered compaction? | Person command / auto-compaction | Post-compaction signal | Official doc URL |
| --- | --- | --- | --- | --- | --- | --- |
| Claude Code (`claude`) | `transcript_path` JSONL (`assistant` `message.usage`: `input_tokens`, `cache_read_input_tokens`, `cache_creation_input_tokens`) | `SessionStart`, `UserPromptSubmit`, `PostToolUse`, `PostToolUseFailure` (`hookSpecificOutput.additionalContext`, 10k char cap) | No config-level token threshold in `settings.json` (only env var `CLAUDE_AUTOCOMPACT_PCT_OVERRIDE` percentage 1–100 / `CLAUDE_CODE_AUTO_COMPACT_WINDOW`; skipped) | `/compact` or auto-compaction; `PreCompact` / `PostCompact` hooks | `SessionStart` with `source = "compact"` | https://code.claude.com/docs/en/hooks · https://code.claude.com/docs/en/settings |
| Codex (`codex`) | Rollout JSONL (`event_msg` `token_count` `last_token_usage`) | `SessionStart`, `UserPromptSubmit`, `PostToolUse` (`hookSpecificOutput.additionalContext`, `additionalContextLimit`) | Yes (`model_auto_compact_token_limit` in `config.toml`, synced via reversible manifest) | `/compact` or `model_auto_compact_token_limit` in `config.toml`; `PreCompact` / `PostCompact` hooks | `SessionStart` (`source = "compact"`) / `context_compacted` in rollout | https://developers.openai.com/codex/hooks · https://developers.openai.com/codex/config-reference |
| Antigravity (`agy`) | `transcriptPath` JSONL (`PLANNER_RESPONSE`: `input_tokens`, `cache_read_tokens`) | `SessionStart` (`injectSteps[].systemMessage`), `PreInvocation` (`injectSteps[].ephemeralMessage`) | No | `/compact` in CLI | None documented | https://antigravity.google/docs/hooks?tab=cli · https://antigravity.google/docs/cli/settings |
| Cursor (`cursor`) | Transcript JSONL has no usage fields | `sessionStart`, `postToolUse`, `postToolUseFailure` (`additional_context`; `beforeSubmitPrompt` defers) | No | Native / start new chat with state file | None documented | https://cursor.com/docs/hooks |
| Kimi Code (`kimi`) | `wire.jsonl` (`StatusUpdate.token_usage`: `input_other`, `input_cache_read`, `input_cache_creation`) | None proven (`kimi-cli 1.52.0` does not read `HookResult.stdout`); treated as no-injection + `tkm status` warning | No | `/compact` in CLI | None documented | https://github.com/MoonshotAI/kimi-cli/blob/main/docs/en/customization/hooks.md |
| Codewhale (`deepseek`) | `turn_end` hook payload `usage` (`input_tokens`, `prompt_cache_hit_tokens`, `prompt_cache_write_tokens`) | `tool_call_before` only (`additionalContext`, 2,000 char cap; deferred via `pending_inject`) | No | `/compact` in TUI | None documented | https://github.com/Hmbown/DeepSeek-TUI/blob/main/docs/HOOKS.md |
| opencode (`opencode`) | `~/.local/share/opencode/opencode.db` (`tokens_input`, `tokens_cache_read`, `tokens_cache_write`) | Plugin shim (`session.created`, `chat.message`, `tool.execute.after`); `FoldOnly` gets state file + warning | Via plugin/command | `/compact` / auto-compaction | Plugin compaction hooks | https://opencode.ai/docs/plugins/ |
| Pi (`pi`) | Session JSONL (`usage`: `input`, `cacheRead`, `cacheWrite`) | Extension shim (`session_start`, `before_agent_start`, `tool_result`); `FoldOnly` gets state file + warning | Extension `ctx.compact()` | `/compact` | Extension compaction hooks | https://github.com/badlogic/pi-mono/blob/main/packages/coding-agent/docs/extensions.md |

## Superorchestrator API check

Checked locally via `superorchestrator --help`, `superorchestrator runs --help`, and the `superorchestrator` MCP tool schemas (`fork_agent.json`, `spawn_agent.json`, `send_message.json`):

- `superorchestrator runs` provides only `list`, `show`, `watch`, and `cancel` — there is no CLI `restart` or `fork` command.
- MCP `fork_agent(run, prompt)` forks a *finished* run into a new run with a new `prompt` string; it has no `state_file` parameter and cannot restart an in-flight run.
- MCP `spawn_agent(prompt, ...)` starts a new run with a `prompt` string.
- MCP `send_message(run, text, kind)` messages or resumes a finished run.

Therefore, `tkmd` does not invent a superorchestrator restart API. For orchestrator-launched sessions (`SUPERORCHESTRATOR_RUN_ID` or `RunDetector`), the steering message instructs the agent to update the state file and notes that the parent may finish and call `fork_agent` or `spawn_agent` referencing the state file path in `prompt`, otherwise falling back to compaction.
