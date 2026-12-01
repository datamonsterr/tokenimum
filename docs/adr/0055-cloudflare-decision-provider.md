# ADR 0055: Cloudflare Workers AI System One decision provider

Date: 2026-12-02. Status: accepted (issue #39).

## Context

`tkm-decide` previously targeted only the OpenRouter Decisions API (`https://openrouter.ai/api/alpha/decisions`) with a default chain led by `inception/mercury-decide:free` and `inception/mercury-decide-20260930`. Those Mercury slugs were removed upstream and now return HTTP 404. Meanwhile, Cloudflare Workers AI provides hosted System One decision models (`@cf/cloudflare/clef-flash` 9B and `@cf/cloudflare/clef` 27B) with zero data retention, fast latency, and a 10,000-neuron/day free allocation, plus `@cf/cloudflare/clairic` for typed extraction.

## Decision

1. **Provider abstraction (`decide.provider`).** `tkm-decide` supports `decide.provider = "cloudflare" | "openrouter"`, with `"cloudflare"` as the default. Both providers share the same `DecisionClient`, `Transport` trait, `DecisionCache`, `Budget` spend caps, `SpendLedger`, `Redactor`, and `CalibrationStore`.
2. **Clef-flash → Clef escalation.** Under `cloudflare`, requests first call `decide.cloudflare.flash_model` (default `@cf/cloudflare/clef-flash`, $0.038/M input tokens). When the batch's minimum confidence is below `decide.cloudflare.escalate_below` — or when `clef-flash` fails with a retryable error — the client escalates to `decide.cloudflare.model` (default `@cf/cloudflare/clef`, $0.240/M input tokens). Both attempts are recorded in the spend ledger and gated by the daily and session spend caps.
3. **Escalation gate (`0.0` default; action-driving confidence).** `decide.cloudflare.escalate_below` defaults to `0.0`. For `choice` and `score` questions, confidence uses the returned `confidence` field; for `noul` questions (which return only a probability `p` in `[0, 1]`), confidence is `|2p - 1|`. When a `LoopGuard` batch includes `"stuck"` alongside diagnostic questions (`"progress"`, `"redirect"`), `decision_confidence` evaluates only `"stuck"` (the action-driving question) so secondary questions do not trigger unnecessary escalations.
   In the offline sweep over `{0.0, 0.2, 0.3, 0.4, 0.5, 0.6, 0.7}` on `fixtures/bench` (see `docs/reports/decisions-clef-vs-jev.md`), `escalate_below = 0.0` is the lowest-cost gate whose accuracy at `t_stuck = 0.85` (`48.0%`, 24/50) matches `clef-only` (`48.0%`) and `jev-only` (`48.0%`), at **$0.0182/1k decisions** (cheaper than Jev's **$0.0240/1k** and 4.2x faster at `p50 = 172 ms` vs `724 ms`). Setting `escalate_below = 0.0` means escalation to `@cf/cloudflare/clef` fires **only on retryable `clef-flash` failures**, never on low confidence. The gate remains configurable via `decide.cloudflare.escalate_below` (e.g., `0.2` escalates when `noul` is in `(0.40, 0.60)`), and this default will be revisited with the issue #43 benchmark on real sessions because the synthetic `fixtures/bench` set cannot separate the models.
4. **Credentials & redaction.** Cloudflare credentials (`CLOUDFLARE_ACCOUNT_ID` and `CLOUDFLARE_API_TOKEN`) are read from environment variables first, falling back independently to `~/.config/tokenimum/cloudflare.env` (configurable via `decide.cloudflare.key_file`, restricted from repository config layers, mode `0600` enforced on Unix). Missing credentials degrade cleanly to `CodeOnly(NoKey)` without crashing. Tokens are wrapped in `ApiKey` and redacted in all `Debug` output and error messages.
5. **Clairic.** Fact extraction in `tkm-core::facts::extract` is purely deterministic today (five code-only detectors ported from TokenEconomizer `envfacts.py`); model calls in `tkmd::fold` are `noul` filter/contradiction checks (`fact_filter`, `fact_contradiction`). Per scope, no new LLM extraction pipeline is invented; `decide.cloudflare.clairic_model` (default `@cf/cloudflare/clairic`) is exposed in configuration for future extraction use.
6. **OpenRouter fallback chain (#11).** When `decide.provider = "openrouter"`, the dead `inception/mercury-decide*` slugs are removed from the default chain and replaced with live slugs verified against `/api/v1/models?output_modalities=decisions`: `perplexity/pplx-decider-flash-v1.3:free` (probe-only), `perplexity/pplx-decider-flash-v1.2-20261016`, and `typesafe/jev-1.14-20261014`.
7. **Offline & feature gating.** The `offline` preset (`decide.enabled = false`, `facts.evidence = "code"`) and `decide.enabled` toggle continue to gate all network decision calls.

## Privacy

- Only redacted, bounded (`<= 16 KiB`) digests built by `tkm-decide::digest` and `tkm-decide::redact` leave the machine. Raw session logs, `.env` contents, secret patterns, and paths outside the repository are stripped before any request is sent.
- Cloudflare Workers AI Clef and Clairic models operate with Zero Data Retention (documented on the model pages).

## Consequences

- New users using model-assisted decisions configure `CLOUDFLARE_ACCOUNT_ID` and `CLOUDFLARE_API_TOKEN` in `~/.config/tokenimum/cloudflare.env` (or environment variables), or select `decide.provider = "openrouter"` to continue using `OPENROUTER_API_KEY`.
- Workers AI responses omit `usage.cost`, so `tkm-decide::pricing::cloudflare_cost_usd` computes per-call USD cost from `input_tokens` and documented Workers AI rates (neurons → USD) for ledger and budget enforcement.
