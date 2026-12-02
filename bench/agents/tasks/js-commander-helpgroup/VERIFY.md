# VERIFY holdout-js-commander-helpgroup

Repo https://github.com/tj/commander.js (MIT), base `3b4365777fe3df372c67226054b1021279b629cb`, fix `46c6f6b12829496c1bab71ab11fe00f140d4b3ff` (Preserve help option groups when flags conflict (#2637)). Shape: fix, history policy `squash`.

Procedure (`node benchmarks/clairic-clef/tasks/verify.js holdout-js-commander-helpgroup 2`, run on a `cp -a` copy of `~/.cache/chisle-bench/templates/holdout-js-commander-helpgroup`; `gold.patch` = the fix commit's non-test changes):

1. base, hidden files at base version: `suite_cmd` -> exit 0
2. base + hidden files from `hidden/`: `hidden_cmd` -> exit != 0
3. base + `gold.patch`, hidden files at base version: `suite_cmd` -> exit 0
4. base + `gold.patch` + hidden files: `hidden_cmd` -> exit 0

All four checks passed in both of 2 rounds (fresh `git checkout`/`git clean` between steps).

- suite_cmd: `node --test`
- hidden_cmd: `node --test tests/helpGroup.test.js`
- env: `{"CI": "1"}`
- Suite tests: 1427 passed (node --test)
- Suite wall time: ~3 s
- Hidden tests: base: 2 failed of 29; fix: 29 passed; ~0.3 s
- Template size: 106 MB
- Why noisy: 1427 node:test cases, TAP-ish output.
- Notes: none
