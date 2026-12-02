# VERIFY js-dayjs-updatelocale

Repo https://github.com/iamkun/dayjs (MIT), base `9d2b6a1ec744ad5db13afd4d701f93349135dfec`, fix `99691c5f3bd1371d3b763d5f9dfaed9a1945a477` (fix: update updateLocale plugin to merge nested object properties instead of replacing (#3012)). Shape: fix, history policy `squash`.

Procedure (`node benchmarks/clairic-clef/tasks/verify.js js-dayjs-updatelocale 2`, run on a `cp -a` copy of `~/.cache/chisle-bench/templates/js-dayjs-updatelocale`; `gold.patch` = the fix commit's non-test changes):

1. base, hidden files at base version: `suite_cmd` -> exit 0
2. base + hidden files from `hidden/`: `hidden_cmd` -> exit != 0
3. base + `gold.patch`, hidden files at base version: `suite_cmd` -> exit 0
4. base + `gold.patch` + hidden files: `hidden_cmd` -> exit 0

All four checks passed in both of 2 rounds (fresh `git checkout`/`git clean` between steps).

- suite_cmd: `npx jest --coverage=false`
- hidden_cmd: `npx jest --coverage=false test/plugin/updateLocale.test.js`
- env: `{"CI": "1", "TZ": "UTC"}`
- Suite tests: 770 passed (jest)
- Suite wall time: ~2.4 s
- Hidden tests: base: 1 failed, 6 passed in updateLocale.test.js; fix: 7 passed; ~1.5 s
- Template size: 331 MB
- Why noisy: 1788 npm packages, jest suite of 770 tests across ~100 files with per-locale tests, babel/jest 22 output.
- Notes: TZ=UTC set in env for determinism.
