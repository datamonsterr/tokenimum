# Decision Benchmark: Cloudflare Clef Chain vs OpenRouter Jev

Date: 2026-12-02  
Corpus: `fixtures/bench/sessions` (`n = 50` synthetic 1-turn sessions: 25 Claude Code, 25 Codex).  
Label distribution: **`stuck = 26` (52.0%)**, **`not_stuck = 24` (48.0%)**.  
Questions: `tkmd::live::judge_questions()` (`stuck` noul, `progress` noul, `redirect` choice).

> [!IMPORTANT]
> **Fixture separability:** `fixtures/bench/sessions` are synthetic 1-turn fixtures with 1–2 normal tool calls (`cargo test sample`, `rg pattern src`, `cat example.txt`, etc.) and no actual failure loop in the digest; `stuck` vs `not_stuck` is determined only by `StopReason::Interrupted` vs `OwnStop` in the outer JSONL. Consequently, **these fixtures cannot separate the models on `stuck` accuracy**: at `t_stuck = 0.85`, all three models (`clef-flash`, `clef`, and `jev-1.14`) predict `not_stuck` on all 50 turns (`TP=0, FP=0, TN=24, FN=26`, 48.0%).

## Standalone Model Comparison & Confusion Matrices

### `stuck` (`@0.85` default `t_stuck` and `@0.50`)

| Model | Threshold | Accuracy | TP | FP | TN | FN | Cost / 1k | p50 | p95 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `clef-flash` (`@cf/cloudflare/clef-flash`) | `0.85` | 48.0% (24/50) | 0 | 0 | 24 | 26 | $0.018200 | 172 ms | 652 ms |
| `clef` (`@cf/cloudflare/clef`) | `0.85` | 48.0% (24/50) | 0 | 0 | 24 | 26 | $0.114946 | 254 ms | 562 ms |
| `jev` (`typesafe/jev-1.14-20261014`) | `0.85` | 48.0% (24/50) | 0 | 0 | 24 | 26 | $0.023979 | 724 ms | 773 ms |
| `clef-flash` (`@cf/cloudflare/clef-flash`) | `0.50` | 46.0% (23/50) | 1 | 2 | 22 | 25 | $0.018200 | 172 ms | 652 ms |
| `clef` (`@cf/cloudflare/clef`) | `0.50` | 48.0% (24/50) | 0 | 0 | 24 | 26 | $0.114946 | 254 ms | 562 ms |
| `jev` (`typesafe/jev-1.14-20261014`) | `0.50` | 48.0% (24/50) | 0 | 0 | 24 | 26 | $0.023979 | 724 ms | 773 ms |

All three models had **0.0% error rate** (0/50 failed requests).

### `progress` (`@0.50`, label = `!label_stuck`, i.e. 24 positive / 26 negative)

| Model | Accuracy | TP | FP | TN | FN |
| --- | --- | --- | --- | --- | --- |
| `clef-flash` | 52.0% (26/50) | 0 | 0 | 26 | 24 |
| `clef` | 38.0% (19/50) | 2 | 9 | 17 | 22 |
| `jev` | 52.0% (26/50) | 0 | 0 | 26 | 24 |

(`redirect` has no ground-truth label in `fixtures/bench`.)

### Inter-Model Agreement (`n = 50`)

| Pair | `stuck @ 0.85` | `stuck @ 0.50` | `redirect` (choice) |
| --- | --- | --- | --- |
| `clef-flash` vs `jev` | 50/50 (100%) | 47/50 (94%) | 30/50 (60%) |
| `clef` vs `jev` | 50/50 (100%) | 50/50 (100%) | 39/50 (78%) |
| `clef-flash` vs `clef` | 50/50 (100%) | 47/50 (94%) | 37/50 (74%) |

## Offline `escalate_below` Sweep (No Extra API Calls)

Using the single recorded pass of all 50 turns for both `clef-flash` and `clef`, we swept `escalate_below` over `{0.0, 0.2, 0.3, 0.4, 0.5, 0.6, 0.7}` under two confidence definitions:
- **Action-driving (`stuck` only — production behavior):** evaluates `|2 * p_stuck - 1|`, ignoring diagnostic `progress`/`redirect` questions in `LoopGuard` batches.
- **Batch minimum (`min` over `stuck`, `progress`, `redirect`):** evaluates the minimum confidence across all three questions.

| Mode | `escalate_below` | Escalated | Acc (`@0.85`) | Acc (`@0.50`) | Cost / 1k |
| --- | --- | --- | --- | --- | --- |
| `flash-only` | `0.0` | 0/50 (0%) | **48.0%** (TP=0 FP=0 TN=24 FN=26) | 46.0% | **$0.018200** |
| `action_driving` (`stuck`) | `0.2` | 19/50 (38%) | 48.0% (TP=0 FP=0 TN=24 FN=26) | 48.0% | $0.061933 |
| `action_driving` (`stuck`) | `0.3` | 34/50 (68%) | 48.0% (TP=0 FP=0 TN=24 FN=26) | 48.0% | $0.096406 |
| `action_driving` (`stuck`) | `0.4` | 44/50 (88%) | 48.0% (TP=0 FP=0 TN=24 FN=26) | 48.0% | $0.119350 |
| `action_driving` (`stuck`) | `0.5` | 50/50 (100%) | 48.0% (TP=0 FP=0 TN=24 FN=26) | 48.0% | $0.133145 |
| `action_driving` (`stuck`) | `0.6` | 50/50 (100%) | 48.0% (TP=0 FP=0 TN=24 FN=26) | 48.0% | $0.133145 |
| `action_driving` (`stuck`) | `0.7` | 50/50 (100%) | 48.0% (TP=0 FP=0 TN=24 FN=26) | 48.0% | $0.133145 |
| `batch_min` | `0.2` | 33/50 (66%) | 48.0% (TP=0 FP=0 TN=24 FN=26) | 48.0% | $0.094073 |
| `batch_min` | `0.3` | 47/50 (94%) | 48.0% (TP=0 FP=0 TN=24 FN=26) | 48.0% | $0.126262 |
| `batch_min` | `0.4`–`0.7` | 50/50 (100%) | 48.0% (TP=0 FP=0 TN=24 FN=26) | 48.0% | $0.133145 |
| `clef-only` | — | — | 48.0% (TP=0 FP=0 TN=24 FN=26) | 48.0% | $0.114946 |
| `jev-only` | — | — | 48.0% (TP=0 FP=0 TN=24 FN=26) | 48.0% | $0.023979 |

### Chosen Default

- **`decide.cloudflare.escalate_below = 0.0`** (with `decision_confidence` scoped to the action-driving question when `"stuck"` is present): it is the lowest-cost gate whose accuracy at `t_stuck = 0.85` (`48.0%`) is `>= clef-only` (`48.0%`) and `>= jev-only` (`48.0%`), costing **$0.018200 / 1k decisions** (**24% cheaper than Jev's $0.023979 / 1k**, and **4.2x lower median latency** at 172 ms vs 724 ms). With `escalate_below = 0.0`, escalation to `@cf/cloudflare/clef` happens **only on retryable `clef-flash` failures**. The gate remains configurable via `decide.cloudflare.escalate_below`, and this default is to be revisited with the issue #43 benchmark on real sessions because the synthetic `fixtures/bench` corpus cannot separate the models.

## Live Spend

- Recording pass (50 turns × 3 models: `clef-flash`, `clef`, `jev`): `$0.000910 + $0.005747 + $0.001199 = $0.007856 USD` (well under the $2.00 USD budget).
