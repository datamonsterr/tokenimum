# VERIFY ts-remeda-funnel-pending

Repo https://github.com/remeda/remeda (MIT), base `3dd11cc8d04e985310a214968c52e8729af8f18d`, fix `d02c3bdb5e18cfa53e76f33f4ae525adce515379` (feat(funnel): Add `pendingData` to Return Value (#1411)). Shape: feature, history policy `squash`.

Procedure (`node benchmarks/clairic-clef/tasks/verify.js ts-remeda-funnel-pending 2`, run on a `cp -a` copy of `~/.cache/chisle-bench/templates/ts-remeda-funnel-pending`; `gold.patch` = the fix commit's non-test changes):

1. base, hidden files at base version: `suite_cmd` -> exit 0
2. base + hidden files from `hidden/`: `hidden_cmd` -> exit != 0
3. base + `gold.patch`, hidden files at base version: `suite_cmd` -> exit 0
4. base + `gold.patch` + hidden files: `hidden_cmd` -> exit 0

All four checks passed in both of 2 rounds (fresh `git checkout`/`git clean` between steps).

- suite_cmd: `cd packages/remeda && npx vitest run --project runtime`
- hidden_cmd: `cd packages/remeda && npx vitest run --project runtime src/funnel.test.ts`
- env: `{"CI": "1"}`
- Suite tests: 2390 passed, 10 expected fail, 1 todo (vitest runtime project, 177 files)
- Suite wall time: ~5-7 s
- Hidden tests: base: 1 failed (new pendingData tests) ; fix: all pass; ~2 s
- Template size: 301 MB
- Why noisy: 2.4k runtime tests over 177 files, monorepo with workspaces, very large vendor of tsconfig/vite warnings in output (tsconfig-paths docs warning on every run).
- Notes: Type tests (project "types", test-d.ts) are not part of suite_cmd (slow tsc); node_modules installed with `npm ci --workspace=packages/remeda --include-workspace-root --ignore-scripts`.
