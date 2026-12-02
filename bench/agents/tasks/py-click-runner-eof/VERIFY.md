# VERIFY py-click-runner-eof

Repo https://github.com/pallets/click (BSD-3-Clause), base `b63239d657aab7c4e04667a62e7177f617b37230`, fix `93c6966eb3a575c2b600434d1cc9f4b3aee505ac` (testing/CliRunner: Fix regression related to EOF introduced in 262bdf0). Shape: bisect, history policy `keep:50`.

Procedure (`node benchmarks/clairic-clef/tasks/verify.js py-click-runner-eof 2`, run on a `cp -a` copy of `~/.cache/chisle-bench/templates/py-click-runner-eof`; `gold.patch` = the fix commit's non-test changes):

1. base, hidden files at base version: `suite_cmd` -> exit 0
2. base + hidden files from `hidden/`: `hidden_cmd` -> exit != 0
3. base + `gold.patch`, hidden files at base version: `suite_cmd` -> exit 0
4. base + `gold.patch` + hidden files: `hidden_cmd` -> exit 0

All four checks passed in both of 2 rounds (fresh `git checkout`/`git clean` between steps).

- suite_cmd: `.venv/bin/python -m pytest -q -p no:cacheprovider --deselect tests/test_chain.py::test_pipeline`
- hidden_cmd: `.venv/bin/python -m pytest -q -p no:cacheprovider tests/test_chain.py`
- env: `{"PYTHONPATH": "src", "PYTHONDONTWRITEBYTECODE": "1"}`
- Suite tests: 736 passed, 21 skipped, 1 xfailed (3 test_pipeline cases deselected)
- Suite wall time: ~2.6 s
- Hidden tests: 3 failed at base (test_chain.py::test_pipeline x3); 15 passed + 1 xfailed with fix; ~0.5 s
- Template size: 7 MB
- Why noisy: Bisect shape: 50 real commits of history (first-parent, original authors/messages, tag 8.2.0 kept) with the breaking commit "Raise an exception on end of input in CliRunner" 3 commits before base; `git log`/`git bisect` are useful (verified: `git bisect run` between tag 8.2.0 and HEAD lands on that commit). Suite is ~760 tests.
- Notes: Hidden file tests/test_chain.py is an EXISTING file; the template keeps the base version, whose test_pipeline asserts the buggy "Aborted!" output, so the suite_cmd deselects tests/test_chain.py::test_pipeline (it would fail after a correct fix with the base test file). The agent will probably update that test itself; the grader resets tests/** anyway.
