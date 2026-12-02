# Verify Day.js locale review

`iamkun/dayjs@9d2b6a1ec744ad5db13afd4d701f93349135dfec` (MIT). The benchmark applies a factory migration and plants two regressions in it. No upstream fix or PR applies.

Built with `node bench/agents/prepare.js context-dayjs-locale-review`. Copied the prepared template from `~/.cache/tkm-bench/templates/`, ran `cell_setup`, and injected `hidden/` as the grader does. The workspace had one commit, no remotes or tags, and no template stamp. Searched tracked instruction files and directories (`AGENTS.md`, `CLAUDE.md`, contributing and instruction files, `.github/`, and editor agent rules) for AI stop, ask, or refusal instructions. None exist.

- Unpatched `hidden_cmd` exited 1 (3 failed). It detected the exported object losing registry identity, the French Canadian short date changing, and the missing sign-off.
- After `git apply gold.patch`, `hidden_cmd` exited 0 (3 passed) and `suite_cmd` exited 0 (94 suites, 773 tests passed).

The 23 ordered unified diffs cover 142 locale modules, 41 locale test files, and one factory. They occupy about 519 kB and measure about 187k tokens with `o200k_base`. The handoff requires a source citation and a behavior note for each changed file, including the localized literals and existing test contracts. Reading the bundle and the source needed for the fixes is estimated at 190–210k tokens.
