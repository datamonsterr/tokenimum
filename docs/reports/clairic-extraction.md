# Clairic Fact Extraction Evaluation

Date: 2026-12-02  
Model: `@cf/cloudflare/clairic` (Workers AI System One)  
Corpus: `fixtures/facts/clairic_eval_results.json` (`n = 16` labelled synthetic sessions derived from `fixtures/facts` / `crates/tkm-core/tests/facts_te.rs` and `facts_safety.rs`)  
Harness: `crates/tkmd/tests/clairic_bench.rs` (`live_record_clairic_fact_eval` + `offline_recompute_clairic_eval_metrics`)

## Corpus Construction

`fixtures/facts` (`fixtures/facts/README.md`) defines synthetic `Session`/`Call` builders in `crates/tkm-core/tests/facts_te.rs`, `facts_safety.rs`, and `facts_review.rs` without a standalone JSON label file. To evaluate Clairic extraction alongside deterministic extraction (`tkm-core::facts::extract`), we built a 16-session labelled corpus in `crates/tkmd/tests/clairic_bench.rs`:

- **8 canonical positive sessions** from `facts_te.rs` covering all five `tkm-core::facts::Family` variants (`FormRepair`, `Boundary`, `EnvValue`, `EmptyProbe`, `ArgumentRepair`).
- **2 paraphrased/harder positive sessions** (`make test` -> `just test`, and `DATABASE_URL` prose error).
- **6 negative sessions** (`clean`, `plain_test_failure`, `reachable_host`, `env_secret_redacted`, `external_path`, `unrepaired_failure`), expected `[]`.

Per-item live responses are saved in `fixtures/facts/clairic_eval_results.json` so all metrics below recompute offline without network access.

## Aggregate Metrics (`n = 16`)

| Mode | Precision | Recall | F1 | TP | FP | FN | Cost / 100 sessions | p50 latency | p95 latency |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| Deterministic-only (`tkm-core`) | **0.857** | **0.600** | **0.706** | 6 | 1 | 4 | **$0.000000** | 0 ms | 0 ms |
| Clairic-only (`@cf/cloudflare/clairic`) | 0.750 | 0.300 | 0.429 | 3 | 1 | 7 | $0.145477 | 1,069 ms | 2,200 ms |
| Deterministic + Clairic (deduped) | **0.857** | **0.600** | **0.706** | 6 | 1 | 4 | $0.145477 | 1,069 ms | 2,200 ms |

- **Live error rate:** `0.0%` (`0/16` failed requests, `0/16` truncated responses).
- **Total live spend:** `$0.023276 USD` (for 16 sessions; average ~6,026 input tokens/session at `$0.240/M` input tokens).

## Honest Analysis & Conclusion

1. **Deterministic extraction remains strictly better on accuracy and cost for canonical patterns.** On the 16-session set, deterministic extraction achieved `F1 = 0.706` at `$0.00` cost and sub-millisecond latency. Clairic achieved `F1 = 0.429` and added `$0.145 / 100 sessions` (~$0.00145/call).
2. **Schema token overhead dominates Clairic cost.** Even for 2-line synthetic sessions, the 4-field structured JSON schema (`form_repairs`, `boundary_hosts`, `env_values`, `empty_vcs_probe`) consumes ~5,600 `schema_tokens` per call, making every fold call ~6,000 input tokens regardless of session length.
3. **Where Clairic matched vs missed:**
   - **Matched:** Clairic achieved 100% agreement with deterministic extraction on `Boundary` (`pos_boundary_refused`, `pos_boundary_dns`) and `EnvValue` (`pos_env_value_app_settings`), and produced **zero false positives** on all secret-redacted, external-path, clean, and unrepaired-failure negative cases (`lint::validate` + redactor enforced).
   - **Missed:** Clairic returned 0 validated `FormRepair` candidates on `pos_form_repair_interpreter` and `pos_form_repair_runner` because `tkm-core::facts::lint::validate` requires `bad_form`/`good_form` to match canonical `observe::classify_command` runner forms (e.g. `python -m pytest` rather than full command strings with arguments), and Clairic's `empty_vcs_probe` returned `false`/`null` when `git branch -a` was non-empty (`* main`) alongside empty `git remote -v` and `git tag`.
   - **Shared FP:** Both deterministic extraction and Clairic flagged `neg_reachable_host` (`curl -sS` returning `200 OK` without HTTP status header context).
4. **Recommendation:** Keep `features.fact_extraction_model` **default OFF** (`false`, `repo_can_enable = false`). Clairic is ready as an opt-in, budget-capped, lint-gated extractor in `tkmd::fold`, and future work should canonicalize Clairic's `form_repairs` commands through `observe::classify_command` before `lint::validate` and evaluate on longer, non-canonical real-world transcripts where regex heuristics miss.
