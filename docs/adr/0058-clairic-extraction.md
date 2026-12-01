# ADR 0058: Clairic fact extraction from redacted session evidence

Date: 2026-12-02. Status: accepted (issue #47).

## Context

In ADR 0055 (§5), fact extraction in `tkm-core::facts::extract` was purely deterministic (five rule-based detectors ported from TokenEconomizer `envfacts.py`), while `decide.cloudflare.clairic_model` (default `@cf/cloudflare/clairic`) was exposed in configuration for future structured extraction.

To support model-assisted extraction of repository facts from folded session evidence without weakening safety, budget controls, or deterministic lifecycle guarantees, we need to wire Clairic into `tkmd::fold` behind `tkm-decide`.

## Decision

1. **Feature gate (`features.fact_extraction_model`).** Registered in `crates/tkm-config/src/features.rs` with `default = false` and `repo_can_enable = false` (restricted from repository config layers, live-toggleable via `tkmd::settings::SettingsSource`).
2. **Provider abstraction & Workers AI Clairic schema (`tkm-decide`).** `DecisionClient::extract_clairic` reuses `HttpTransport::cloudflare`, `Redactor`, `Budget` daily/session spend caps, and `SpendLedger` (`Purpose::FactExtraction`, priced via `tkm-decide::pricing::cloudflare_cost_usd` at `@cf/cloudflare/clairic` input-token rates). Request and response shapes follow the live Workers AI Clairic JSON schemas documented in `docs/verified/cloudflare-system-one.md`.
3. **Bounded, redacted evidence only.** `tkmd::fold::extract_clairic_candidates` builds evidence via `tkm_decide::digest::build_extraction_evidence`, passing every prompt, command, and output through `Redactor` and capping payload size at `decide.max_state_bytes` (default 16 KiB).
4. **Same fact lifecycle, never bypassing `fact_filter` or `lint::validate`.**
   - `tkmd::clairic::candidates_from_clairic` maps Clairic answers (`form_repairs`, `boundary_hosts`, `env_values`, `empty_vcs_probe`) into `tkm_core::facts::Candidate` values marked with `FactSource::Clairic` and validates every candidate with `tkm_core::facts::lint::validate`.
   - Candidates are deduplicated against deterministic `extract` IDs (`!deterministic_ids.contains(&c.id)`), then fed into `decide_facts` (`fact_filter` / `fact_contradiction`) and `facts::update_with_candidates` alongside deterministic candidates.
   - `FactSource::Clairic` is persisted in existing `text_params["source"]` (no SQLite schema migration beyond V014) and surfaced in `tkm facts`, `tkm status`, and `tkm why`.

## Alternatives Considered

- **Replacing deterministic extraction with Clairic:** Rejected. Deterministic extraction is free, sub-millisecond, and scored higher (`F1 = 0.706` vs `0.429`) on `fixtures/facts` (see `docs/reports/clairic-extraction.md`).
- **Adding a new SQLite column for `source`:** Rejected. Storing `source = "clairic"` in `text_params` avoids a V015 schema migration while remaining backward-compatible with existing `FactRecord` rows.

## Consequences

- `features.fact_extraction_model` remains off by default due to ~5,600 schema tokens per Clairic request (`~$0.145 / 100 sessions`, `p50 = 1,069 ms`), and can be toggled live by users who opt in.
- Every model-extracted fact is visibly marked `[clairic]` / `(model-extracted)` in CLI reports and governed by the same `fact_filter`, contradiction, and `lint::validate` safety boundaries as deterministic facts.
