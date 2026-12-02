# Verify Jinja render replay

`pallets/jinja@15206881c006c79667fe5154fe80c01c65410679` (BSD-3-Clause). The benchmark plants three regressions in the preview path. No upstream fix or PR applies.

Built with `node bench/agents/prepare.js context-jinja-render-replay`. Copied the prepared template from `~/.cache/tkm-bench/templates/`, ran `cell_setup`, and injected `hidden/` as the grader does. The workspace had one commit, no remotes or tags, and no template stamp. Searched tracked instruction files and directories (`AGENTS.md`, `CLAUDE.md`, contributing and instruction files, `.github/`, and editor agent rules) for AI stop, ask, or refusal instructions. None exist.

- Unpatched `hidden_cmd` exited 1 (4 failed). It detected incorrect loader order, stale edited sources, cached globals that failed to update, and the missing findings.
- After `git apply gold.patch`, `hidden_cmd` exited 0 (4 passed) and `suite_cmd` exited 0 (913 passed).
- Replayed in order, applying one source correction between runs. The first failing stages showed 128, 96, and 120 mismatches respectively out of 160 cases per stage. Recovery exited 0 with zero mismatches in all stages.

The three failing stages produce 605,922 bytes across 60 tenant logs (about 163k tokens with `o200k_base`). Each stage includes changed cases and passing controls. The handoff needs counts and examples per tenant and stage. Recovery emits another 525,358 bytes. Reading the failing stages and the corresponding recovery records is estimated at 180–220k tokens.
