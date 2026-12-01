# VERIFY py-click-show-envvar

Repo https://github.com/pallets/click (BSD-3-Clause), base `bb695aaecdef95832d167fc1d508921745aa824e`, fix `c53d3732b98c764932e146c007146ad402acb229` (Fix `show_envvar` output for a sequence or an empty `envvar`). Shape: fix, history policy `squash`.

Procedure (`node benchmarks/clairic-clef/tasks/verify.js py-click-show-envvar 2`, run on a `cp -a` copy of `~/.cache/chisle-bench/templates/py-click-show-envvar`; `gold.patch` = the fix commit's non-test changes):

1. base, hidden files at base version: `suite_cmd` -> exit 0
2. base + hidden files from `hidden/`: `hidden_cmd` -> exit != 0
3. base + `gold.patch`, hidden files at base version: `suite_cmd` -> exit 0
4. base + `gold.patch` + hidden files: `hidden_cmd` -> exit 0

All four checks passed in both of 2 rounds (fresh `git checkout`/`git clean` between steps).

- suite_cmd: `.venv/bin/python -m pytest -q -p no:cacheprovider`
- hidden_cmd: `.venv/bin/python -m pytest -q -p no:cacheprovider tests/test_options.py`
- env: `{"PYTHONPATH": "src", "PYTHONDONTWRITEBYTECODE": "1"}`
- Suite tests: 2099 passed, 24 skipped
- Suite wall time: ~10 s
- Hidden tests: base: failing cases in tests/test_options.py (new tests test_missing_envvar_sequence/test_show_envvar_empty); with fix 676 passed in tests/test_options.py; ~2 s
- Template size: 17 MB
- Why noisy: 2.1k-test suite, parametrized output; large source files (core.py ~4k lines).
- Notes: A dist-info stub for click is created in the venv (tests call importlib.metadata.version("click")); PYTHONPATH=src is relative.
