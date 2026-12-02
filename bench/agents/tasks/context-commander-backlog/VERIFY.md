`tj/commander.js@86a2bae59114d723fc36bb2bbf44b922a5f586be` · 12 independent regressions in seven modules. Four upstream reversions and eight planted regressions.

Modules are `index.js`, `lib/argument.js`, `lib/command.js`, `lib/error.js`, `lib/help.js`, `lib/option.js`, and `lib/suggestSimilar.js`.

Built with `prepare.js` and replayed in a copy using Node 24. The template had one root commit, no refs to upstream history, no remotes or tags, and no hidden tests. A case-insensitive `rg` scan for AI and stop/ask/refuse language in tracked `AGENTS.md`, `CLAUDE.md`, `CONTRIBUTING*`, and `.github/` found no matches across six files.

- Template and normal suite · exit 0, 1,390 Node tests passed and both TypeScript checks passed.
- Template and hidden tests · exit 1, all 12 failed.
- Template with `gold.patch` and hidden tests · exit 0, all 12 passed. Applying each fix in isolation passed its matching hidden test and left the other 11 failing.
- Template with `gold.patch` and normal suite before injection · exit 0, 1,390 Node tests passed. Both TypeScript checks passed.
- Template with `gold.patch` and normal suite, after injection as in grading · exit 0, 1,402 Node tests passed and both TypeScript checks passed.
