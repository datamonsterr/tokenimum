### Per arm

| arm | runs | pass | pass rate | invalid | flaky | cost median | min-max | total | cost/task | in tok (med) | cached tok (med) | out tok (med) | total tok (med) | wall s (med) | quota (med) | keepalive pings | ctx budget ev | routing ev | codex compactions |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| context_budget | 12 | 8 | 67% | 1 | 0 | N/A | N/A | N/A | N/A | 420892 | 382592 | 4774 | 425315 | 171 | 0.50% | 0 | 21 | 0 | 17 |
| off | 12 | 9 | 75% | 1 | 0 | N/A | N/A | N/A | N/A | 581084 | 537216 | 6155 | 587780 | 182 | 0.00% | 0 | 0 | 0 | 0 |
| cache_keepalive | N/A on Codex (plan login refused, ADR 0054) | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - |
| model_routing | N/A on Codex (plan login refused, ADR 0054) | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - |

### Per arm x task

| arm / task | runs | pass | pass rate | invalid | flaky | cost median | min-max | total | cost/task | in tok (med) | cached tok (med) | out tok (med) | total tok (med) | wall s (med) | quota (med) | keepalive pings | ctx budget ev | routing ev | codex compactions |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| context_budget / context-click-backlog | 3 | 0 | 0% | 0 | 0 | N/A | N/A | N/A | N/A | 630573 | 568448 | 7093 | 637666 | 269 | 1.00% | 0 | 9 | 0 | 7 |
| context_budget / context-commander-backlog | 3 | 2 | 67% | 1 | 0 | N/A | N/A | N/A | N/A | 350659 | 316544 | 3299 | 353958 | 118 | 0.00% | 0 | 3 | 0 | 3 |
| context_budget / context-dayjs-backlog | 3 | 3 | 100% | 0 | 0 | N/A | N/A | N/A | N/A | 475110 | 418048 | 4497 | 479607 | 168 | 0.00% | 0 | 6 | 0 | 4 |
| context_budget / context-jinja-backlog | 3 | 3 | 100% | 0 | 0 | N/A | N/A | N/A | N/A | 391689 | 336768 | 4774 | 396462 | 173 | 0.00% | 0 | 3 | 0 | 3 |
| off / context-click-backlog | 3 | 0 | 0% | 1 | 0 | N/A | N/A | N/A | N/A | 1916622 | 1851136 | 11684 | 1928306 | 350 | 1.00% | 0 | 0 | 0 | 0 |
| off / context-commander-backlog | 3 | 3 | 100% | 0 | 0 | N/A | N/A | N/A | N/A | 514192 | 470656 | 3347 | 517510 | 114 | 0.00% | 0 | 0 | 0 | 0 |
| off / context-dayjs-backlog | 3 | 3 | 100% | 0 | 0 | N/A | N/A | N/A | N/A | 1032678 | 975360 | 6005 | 1038683 | 184 | 1.00% | 0 | 0 | 0 | 0 |
| off / context-jinja-backlog | 3 | 3 | 100% | 0 | 0 | N/A | N/A | N/A | N/A | 572829 | 532096 | 6304 | 579133 | 181 | 0.00% | 0 | 0 | 0 | 0 |

### Per task (mean total tokens and hidden passes, 3 runs each)

| Task | `off` mean total tokens | `off` hidden pass | `context_budget` (35k) mean total tokens | Delta vs `off` | `context_budget` hidden pass |
| --- | --- | --- | --- | --- | --- |
| `context-click-backlog` | 1.77M | 0/3 | 0.72M | −59.4% | 0/3 |
| `context-commander-backlog` | 0.52M | 3/3 | 0.37M | −28.4% | 3/3 |
| `context-dayjs-backlog` | 0.86M | 3/3 | 0.42M | −50.5% | 3/3 |
| `context-jinja-backlog` | 0.52M | 3/3 | 0.40M | −23.2% | 3/3 |
| **Sum (all 12 cells)** | **10.99M** | **9/12** | **5.74M** | **−47.8%** | **9/12** |

`context-click-backlog` fails in both arms (11/12 hidden tests passed in all 6 cells). Geometric-mean total-token ratio across the 4 tasks: **0.577** (`context_budget` vs `off`).

### Per account

| account | runs | pass | pass rate | invalid | flaky | cost median | min-max | total | cost/task | in tok (med) | cached tok (med) | out tok (med) | total tok (med) | wall s (med) | quota (med) | keepalive pings | ctx budget ev | routing ev | codex compactions |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| codex-1 | 12 | 9 | 75% | 0 | 0 | N/A | N/A | N/A | N/A | 510916 | 471232 | 4774 | 514703 | 171 | 0.50% | 0 | 10 | 0 | 8 |
| codex-3 | 12 | 8 | 67% | 2 | 0 | N/A | N/A | N/A | N/A | 510654 | 468352 | 5102 | 514912 | 179 | 0.00% | 0 | 11 | 0 | 9 |

pass = hidden tests and suite pass and run not invalid. cost/task = total cost of all runs (failed and invalid included) / passed runs. Token and quota columns are medians per run.
