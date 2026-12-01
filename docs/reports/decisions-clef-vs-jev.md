# Decision Benchmark: Cloudflare Clef Chain vs OpenRouter Jev

Date: 2026-12-02  
Corpus: `fixtures/bench/sessions` (all 50 synthetic sessions: 25 Claude Code, 25 Codex; 1 turn each, `n = 50`).  
Questions: `tkmd::live::judge_questions()` (`stuck` noul, `progress` noul, `redirect` choice).

> [!NOTE]
> Per ADR 0045, `fixtures/bench/sessions` are synthetic 1-turn fixtures designed to exercise the normalization, redaction, digest, and decision plumbing rather than represent real-world agent sessions.

## Summary Table

| Chain | Sample (`n`) | Accuracy (`>= 0.85` / `>= 0.50`) | Cost / 1k decisions | Total cost | p50 latency | p95 latency | Error rate | Escalated |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| **Clef chain** (`@cf/cloudflare/clef-flash` → `@cf/cloudflare/clef`, `escalate_below = 0.70`) | 50 | 48.0% (24/50) / 48.0% (24/50) | $0.133145 | $0.006657 | 376 ms | 894 ms | 0.0% (0/50) | 100% (50/50) |
| **Jev** (`typesafe/jev-1.14-20261014` via OpenRouter) | 50 | 48.0% (24/50) / 48.0% (24/50) | $0.023979 | $0.001199 | 742 ms | 820 ms | 0.0% (0/50) | N/A |

Total live benchmark spend: **$0.007856 USD** (budget cap: $2.00 USD).

## Observations

- **Accuracy parity:** Both chains produced identical `stuck` accuracy (24/50 = 48.0% at both `t_stuck = 0.85` and `0.50`) on the 50 synthetic fixtures.
- **Latency:** Even with 2 sequential Workers AI calls per turn (flash + escalation), the Clef chain achieved a 2x lower median latency (`p50 = 376 ms` vs `742 ms` for Jev), with comparable tail latency (`p95 = 894 ms` vs `820 ms`).
- **Escalation & cost:** On these synthetic 1-turn digests, `clef-flash` had minimum batch confidence `< 0.70` on all 50 turns, triggering escalation to 27B `@cf/cloudflare/clef` ($0.240/M input tokens) and resulting in 100 ledger rows ($0.133/1k). When `clef-flash` answers at or above the `0.70` gate without escalating, its rate is $0.038/M input tokens (and Workers AI accounts include 10,000 free Neurons/day).

## Raw Output

```text
CF_BENCH total=50 correct_085=24 correct_050=24 escalated=50 errors=0 total_cost_usd=0.00665727 cost_per_1k=0.133145 p50_ms=376 p95_ms=894 ledger_rows=100
JEV_BENCH total=50 correct_085=24 correct_050=24 errors=0 total_cost_usd=0.00119897 cost_per_1k=0.023979 p50_ms=742 p95_ms=820 ledger_rows=50
```
