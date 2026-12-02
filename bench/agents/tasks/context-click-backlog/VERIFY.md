`pallets/click@bb695aaecdef95832d167fc1d508921745aa824e` · 12 independent regressions in 12 modules. Nine upstream reversions and three planted regressions.

Modules under `src/click/` in backlog order are `utils.py`, `_utils.py`, `core.py`, `formatting.py`, `exceptions.py`, `shell_completion.py`, `decorators.py`, `termui.py`, `parser.py`, `types.py`, `_compat.py`, and `testing.py`.

Built with `prepare.js` and replayed in a copy using Python 3.12. The template had one root commit, no refs to upstream history, no remotes or tags, and no hidden tests. A case-insensitive `rg` scan for AI and stop/ask/refuse language in tracked `AGENTS.md`, `CLAUDE.md`, `CONTRIBUTING*`, and `.github/` found no matches across 10 files.

- Template and normal suite · exit 0, 1,892 passed.
- Template and hidden tests · exit 1, all 12 failed.
- Template with `gold.patch` and hidden tests · exit 0, all 12 passed. Applying each fix in isolation passed its matching hidden test and left the other 11 failing.
- Template with `gold.patch` and normal suite before injection · exit 0, 1,892 passed.
- Template with `gold.patch` and normal suite, after injection as in grading · exit 0, 1,904 passed. Both suite runs recorded 24 skips and one expected failure.
