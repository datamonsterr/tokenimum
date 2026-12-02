# Verify Pygments state refactor

`pygments/pygments@cfca62e6e95136e48a255e8cbffb0bbe1d98456c` (BSD-2-Clause). The state directive migration is benchmark-authored. No upstream fix or PR applies.

Built with `node bench/agents/prepare.js context-pygments-state-refactor`. Copied the prepared template from `~/.cache/tkm-bench/templates/`, ran `cell_setup`, and injected `hidden/` as the grader does. The workspace had one commit, no remotes or tags, and no template stamp. Searched tracked instruction files and directories (`AGENTS.md`, `CLAUDE.md`, contributing and instruction files, `.github/`, and editor agent rules) for AI stop, ask, or refusal instructions. None exist.

- Unpatched `hidden_cmd` exited 1 (3 failed). The new spelling, the migrated definitions, and the state catalog were absent.
- After `git apply gold.patch`, `hidden_cmd` exited 0 (3 passed) and `suite_cmd` exited 0 (5,180 passed, 16 skipped).

The refactor touches 137 lexer modules. The source excerpts contain the splice directives and neighboring rules needed to check precedence and state ownership. They occupy 623,254 bytes and measure about 183k tokens with `o200k_base`. The checked catalog contains 1,760 literal splice rows, including repeated targets with different rule positions. Estimated read with the parser and development guide is 185–200k tokens.
