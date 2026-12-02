# Verify Click CI handoff

`pallets/click@bb695aaecdef95832d167fc1d508921745aa824e` (BSD-3-Clause). The benchmark plants a forwarding regression and captures a downstream acceptance matrix. No upstream fix or PR applies.

Built with `node bench/agents/prepare.js context-click-ci-handoff`. Copied the prepared template from `~/.cache/tkm-bench/templates/`, ran `cell_setup`, and injected `hidden/` as the grader does. The workspace had one commit, no remotes or tags, and no template stamp. Searched tracked instruction files and directories (`AGENTS.md`, `CLAUDE.md`, contributing and instruction files, `.github/`, and editor agent rules) for AI stop, ask, or refusal instructions. None exist.

- Unpatched `hidden_cmd` exited 1 (8 failed, 2 passed). False, zero, empty values, and explicit null were dropped during forwarding.
- After `git apply gold.patch`, `hidden_cmd` exited 0 (10 passed) and `suite_cmd` exited 0 (2,109 passed, 24 skipped, 1 xfailed).

The 64 logs occupy 2,130,908 bytes across 32 paired shards and 1,152 cases. The case headers and three actual handoff records in both captures alone measure about 176k tokens with `o200k_base`. Keeping the fallback and override declarations brings that to about 201k, before reading Click source. The worksheet covers all shards, including unaffected controls. The narrative needs representative full traces for each affected value type because intended overrides and faulty handoffs share warning text. The snapshot contains 136 mismatched cases across 27 shards. Token counts estimate material read.
