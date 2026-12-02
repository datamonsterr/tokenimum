`iamkun/dayjs@d3e43be0489ff1d010aca42b3115b6059215ed60` · 12 independent regressions in 12 modules, all upstream reversions.

Modules under `src/` in backlog order are `plugin/timezone`, `constant.js`, `plugin/updateLocale`, `plugin/negativeYear`, `plugin/customParseFormat`, `plugin/duration`, `plugin/minMax`, `plugin/dayOfYear`, `locale/it.js`, `locale/en-au.js`, `locale/km.js`, and `plugin/objectSupport`.

Built with `prepare.js` and replayed in a copy using Node 24. The template had one root commit, no refs to upstream history, no remotes or tags, and no hidden tests. A case-insensitive `rg` scan for AI and stop/ask/refuse language in tracked `AGENTS.md`, `CLAUDE.md`, `CONTRIBUTING*`, and `.github/` found no matches across six files.

- Template and normal suite · exit 0, all eight time-zone passes and 784 tests in 93 suites in the final Jest pass.
- Template and hidden tests · exit 1, all 12 failed. The hidden command uses New York time to expose the negative-year UTC shift.
- Template with `gold.patch` and hidden tests · exit 0, all 12 passed. Applying each fix in isolation passed its matching hidden test and left the other 11 failing.
- Template with `gold.patch` and normal suite before injection · exit 0, all eight time-zone passes and 784 tests in 93 suites in the final Jest pass.
- Template with `gold.patch` and normal suite, after injection as in grading · exit 0, all eight time-zone passes and 796 tests in 94 suites in the final Jest pass.

The full upstream `npm test` matrix runs with coverage collection disabled so it can pass before the withheld regressions are injected. An existing ambiguous-clock test uses a fixed summer date so the expected choice during the fall-back overlap stays reproducible year-round.
