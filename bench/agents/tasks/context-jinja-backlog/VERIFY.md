`pallets/jinja@15206881c006c79667fe5154fe80c01c65410679` · 12 independent regressions in 11 modules. Nine upstream reversions and three planted regressions.

Modules under `src/jinja2/` in backlog order are `idtracking.py`, `filters.py`, `utils.py`, `environment.py`, `compiler.py`, `runtime.py`, `parser.py`, `utils.py`, `bccache.py`, `loaders.py`, `lexer.py`, and `ext.py`.

Built with `prepare.js` and replayed in a copy using Python 3.12. The template had one root commit, no refs to upstream history, no remotes or tags, and no hidden tests. A case-insensitive `rg` scan for AI and stop/ask/refuse language in tracked `AGENTS.md`, `CLAUDE.md`, `CONTRIBUTING*`, and `.github/` found no matches across seven files.

- Template and normal suite · exit 0, 896 passed.
- Template and hidden tests · exit 1, all 12 failed.
- Template with `gold.patch` and hidden tests · exit 0, all 12 passed. Applying each fix in isolation passed its matching hidden test and left the other 11 failing.
- Template with `gold.patch` and normal suite before injection · exit 0, 896 passed.
- Template with `gold.patch` and normal suite, after injection as in grading · exit 0, 908 passed.
