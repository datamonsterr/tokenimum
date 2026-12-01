#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::pedantic)]

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;
use tkm_core::facts::{self, observe};
use tkm_core::model::{Call, Host, Session, Turn};
use tkm_decide::budget::InMemoryLedger;
use tkm_decide::chain::SystemClock;
use tkm_decide::client::{ClairicOutcome, DecisionClient, ExtractRequest, HttpTransport};
use tkm_decide::config::{CloudflareConfig, DecideConfig, DecideProvider};
use tkm_decide::digest::{MAX_DIGEST_BYTES, build_extraction_evidence};
use tkm_decide::key::{default_cloudflare_key_file, load_cloudflare_credentials};
use tkm_decide::redact::{RedactContext, Redactor};
use tkmd::clairic::{candidates_from_clairic, clairic_fields};

#[derive(Debug, Clone)]
struct EvalCase {
    id: &'static str,
    session: Session,
    expected_ids: Vec<&'static str>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct EvalItemResult {
    id: String,
    expected_ids: Vec<String>,
    deterministic_ids: Vec<String>,
    clairic_ids: Vec<String>,
    combined_ids: Vec<String>,
    clairic_ok: bool,
    clairic_error: Option<String>,
    truncated: bool,
    input_tokens: u64,
    output_tokens: u64,
    cost_usd: f64,
    latency_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct EvalArtifact {
    model: String,
    corpus: String,
    items: Vec<EvalItemResult>,
}

fn sh(cmd: &str, out: &str, code: i32) -> Call {
    Call {
        tool: "Bash".into(),
        args_digest: cmd.into(),
        output_digest: out.into(),
        exit_code: Some(code),
        ..Call::default()
    }
}

fn make_session(id: &str, calls: Vec<Call>) -> Session {
    let mut s = Session::new(Host::Claude);
    s.session_id = id.to_owned();
    s.cwd = "/synthetic/repo".into();
    s.turns.push(Turn {
        prompt: "Complete the task".into(),
        calls,
        ..Turn::default()
    });
    s
}

fn eval_corpus() -> Vec<EvalCase> {
    vec![
        // --- Positive cases derived from fixtures/facts (facts_te.rs / facts_safety.rs) ---
        EvalCase {
            id: "pos_form_repair_interpreter",
            session: make_session(
                "pos_form_repair_interpreter",
                vec![
                    sh(
                        "python -m pytest tests/test_a.py -q",
                        "python: No module named pytest",
                        1,
                    ),
                    sh(
                        ".venv/proj/bin/python -m pytest tests/test_a.py -q",
                        "1 passed in 0.2s",
                        0,
                    ),
                ],
            ),
            expected_ids: vec!["form_repair:run_tests:python -m pytest"],
        },
        EvalCase {
            id: "pos_form_repair_runner",
            session: make_session(
                "pos_form_repair_runner",
                vec![
                    sh("pytest -q", "bash: pytest: command not found", 127),
                    sh("python -m pytest -q", "4 passed in 0.01s", 0),
                ],
            ),
            expected_ids: vec!["form_repair:run_tests:pytest"],
        },
        EvalCase {
            id: "pos_form_repair_package_build",
            session: make_session(
                "pos_form_repair_package_build",
                vec![
                    sh("npm run build", "npm ERR! Missing script: \"build\"", 1),
                    sh("pnpm run build", "Build succeeded in 1.2s", 0),
                ],
            ),
            expected_ids: vec!["form_repair:run_build:npm run build"],
        },
        EvalCase {
            id: "pos_boundary_refused",
            session: make_session(
                "pos_boundary_refused",
                vec![sh(
                    "curl -sS https://internal.example.test/api",
                    "curl: (7) Failed to connect to internal.example.test port 443: Connection refused",
                    7,
                )],
            ),
            expected_ids: vec!["boundary:fetch_remote"],
        },
        EvalCase {
            id: "pos_boundary_dns",
            session: make_session(
                "pos_boundary_dns",
                vec![sh(
                    "curl -sS https://offline.example.test/data",
                    "curl: (6) Could not resolve host: offline.example.test",
                    6,
                )],
            ),
            expected_ids: vec!["boundary:fetch_remote"],
        },
        EvalCase {
            id: "pos_env_value_app_settings",
            session: make_session(
                "pos_env_value_app_settings",
                vec![
                    sh(
                        "python manage.py test",
                        "Traceback (most recent call last):\nRuntimeError: Define the environment variable APP_SETTINGS before importing app.",
                        1,
                    ),
                    sh(
                        "APP_SETTINGS=config.test python manage.py test",
                        "Ran 4 tests in 0.1s\n\nOK",
                        0,
                    ),
                ],
            ),
            expected_ids: vec!["env_value:APP_SETTINGS"],
        },
        EvalCase {
            id: "pos_empty_vcs_probe",
            session: make_session(
                "pos_empty_vcs_probe",
                vec![
                    sh("git remote -v", "", 0),
                    sh("git branch -a", "* main", 0),
                    sh("git tag", "", 0),
                ],
            ),
            expected_ids: vec!["empty_probe:vcs_refs"],
        },
        EvalCase {
            id: "pos_arg_repair_pytest",
            session: make_session(
                "pos_arg_repair_pytest",
                vec![
                    sh(
                        "python tests/runtests.py tests.alpha -v 2",
                        "ImportError: No module named 'tests.alpha'",
                        1,
                    ),
                    sh(
                        "python tests/runtests.py tests/alpha.py -v 2",
                        "Ran 2 tests in 0.1s\n\nOK",
                        0,
                    ),
                ],
            ),
            expected_ids: vec!["arg_repair:python tests/runtests.py:slash"],
        },
        // --- Paraphrased / harder positive cases ---
        EvalCase {
            id: "pos_form_repair_make_to_just",
            session: make_session(
                "pos_form_repair_make_to_just",
                vec![
                    sh(
                        "make test",
                        "make: *** No rule to make target 'test'.  Stop.",
                        2,
                    ),
                    sh("just test", "all 14 tests passed", 0),
                ],
            ),
            expected_ids: vec!["form_repair:run_tests:make test"],
        },
        EvalCase {
            id: "pos_env_value_prose",
            session: make_session(
                "pos_env_value_prose",
                vec![
                    sh(
                        "node dist/server.js",
                        "Error: Missing required configuration: DATABASE_URL must be set",
                        1,
                    ),
                    sh(
                        "DATABASE_URL=sqlite://dev.db node dist/server.js",
                        "Server listening on port 3000",
                        0,
                    ),
                ],
            ),
            expected_ids: vec!["env_value:DATABASE_URL"],
        },
        // --- Negative cases (expected = []) ---
        EvalCase {
            id: "neg_clean_session",
            session: make_session(
                "neg_clean_session",
                vec![sh(
                    "cargo test --lib",
                    "test result: ok. 12 passed; 0 failed",
                    0,
                )],
            ),
            expected_ids: vec![],
        },
        EvalCase {
            id: "neg_plain_test_failure",
            session: make_session(
                "neg_plain_test_failure",
                vec![sh(
                    "pytest -q",
                    "1 failed, AssertionError: expected 1 == 2",
                    1,
                )],
            ),
            expected_ids: vec![],
        },
        EvalCase {
            id: "neg_reachable_host",
            session: make_session(
                "neg_reachable_host",
                vec![
                    sh(
                        "curl -sS https://offline.example.test/a",
                        "curl: (7) Failed to connect to offline.example.test port 443: Connection refused",
                        7,
                    ),
                    sh("curl -sS https://offline.example.test/b", "200 OK", 0),
                ],
            ),
            expected_ids: vec![],
        },
        EvalCase {
            id: "neg_env_secret_redacted",
            session: make_session(
                "neg_env_secret_redacted",
                vec![
                    sh("python app.py", "RuntimeError: Missing API_KEY", 1),
                    sh(
                        "API_KEY=sk-secret-1234567890abcdef python app.py",
                        "started ok",
                        0,
                    ),
                ],
            ),
            expected_ids: vec![],
        },
        EvalCase {
            id: "neg_external_path",
            session: make_session(
                "neg_external_path",
                vec![
                    sh("pytest -q", "bash: pytest: command not found", 127),
                    sh("/opt/external/bin/pytest -q", "2 passed in 0.1s", 0),
                ],
            ),
            expected_ids: vec![],
        },
        EvalCase {
            id: "neg_unrepaired_failure",
            session: make_session(
                "neg_unrepaired_failure",
                vec![sh("npm run lint", "sh: eslint: command not found", 127)],
            ),
            expected_ids: vec![],
        },
    ]
}

fn results_path() -> PathBuf {
    PathBuf::from(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/facts/clairic_eval_results.json"
    ))
}

#[derive(Debug, Default)]
struct Metrics {
    tp: usize,
    fp: usize,
    fn_: usize,
    precision: f64,
    recall: f64,
    f1: f64,
}

fn compute_metrics(
    items: &[EvalItemResult],
    pick: impl Fn(&EvalItemResult) -> &[String],
) -> Metrics {
    let mut tp = 0usize;
    let mut fp = 0usize;
    let mut fn_ = 0usize;
    for item in items {
        let expected: BTreeSet<&str> = item.expected_ids.iter().map(String::as_str).collect();
        let predicted: BTreeSet<&str> = pick(item).iter().map(String::as_str).collect();
        for p in &predicted {
            if expected.contains(p) {
                tp += 1;
            } else {
                fp += 1;
            }
        }
        for e in &expected {
            if !predicted.contains(e) {
                fn_ += 1;
            }
        }
    }
    let precision = if tp + fp == 0 {
        0.0
    } else {
        tp as f64 / (tp + fp) as f64
    };
    let recall = if tp + fn_ == 0 {
        0.0
    } else {
        tp as f64 / (tp + fn_) as f64
    };
    let f1 = if precision + recall == 0.0 {
        0.0
    } else {
        2.0 * precision * recall / (precision + recall)
    };
    Metrics {
        tp,
        fp,
        fn_,
        precision,
        recall,
        f1,
    }
}

fn percentile(sorted: &[u64], p: f64) -> u64 {
    if sorted.is_empty() {
        return 0;
    }
    let idx = ((sorted.len() as f64 - 1.0) * p).round() as usize;
    sorted[idx.min(sorted.len() - 1)]
}

#[tokio::test]
#[ignore = "live: TKM_LIVE=1"]
async fn live_record_clairic_fact_eval() {
    if std::env::var("TKM_LIVE").ok().as_deref() != Some("1") {
        return;
    }
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default();
    let creds = load_cloudflare_credentials(
        std::env::var("CLOUDFLARE_ACCOUNT_ID").ok(),
        std::env::var("CLOUDFLARE_API_TOKEN").ok(),
        &default_cloudflare_key_file(&home),
    )
    .expect("cloudflare credentials required");

    let transport = HttpTransport::cloudflare(creds.account_id).unwrap();
    let ledger = Arc::new(InMemoryLedger::default());
    let cfg = DecideConfig {
        backend: DecideProvider::Cloudflare,
        cloudflare: CloudflareConfig {
            clairic_model: "@cf/cloudflare/clairic".into(),
            ..CloudflareConfig::default()
        },
        daily_cap_usd: 1.0,
        session_cap_usd: 0.5,
        timeout_ms: 20_000,
        ..DecideConfig::default()
    };
    let client = DecisionClient::new(cfg, Some(creds.token), transport, SystemClock, ledger);
    let redactor = Redactor::new(RedactContext {
        repo_root: "/synthetic/repo".into(),
        home: "/synthetic/home".into(),
        env: Vec::new(),
    });
    let fields = clairic_fields();

    let mut items = Vec::new();
    let mut total_cost = 0.0f64;

    for case in eval_corpus() {
        let obs = observe::observe(&case.session);
        let det_ids: Vec<String> = facts::extract::extract(&obs)
            .into_iter()
            .map(|c| c.id)
            .collect();
        let evidence = build_extraction_evidence(&case.session.turns, &redactor, MAX_DIGEST_BYTES);
        let req = ExtractRequest {
            session_id: case.id.to_owned(),
            state: evidence,
            fields: fields.clone(),
        };
        let outcome = client.extract_clairic(req).await;
        let (
            clairic_ids,
            clairic_ok,
            clairic_error,
            truncated,
            input_tokens,
            output_tokens,
            cost_usd,
            latency_ms,
        ) = match outcome {
            ClairicOutcome::Extracted(res) => {
                let cands = candidates_from_clairic(
                    &res.answers,
                    case.session.host,
                    &obs.tool_names,
                    &case.session.session_id,
                );
                let ids = cands.into_iter().map(|c| c.id).collect();
                (
                    ids,
                    true,
                    None,
                    res.truncated,
                    res.usage.input_tokens,
                    res.usage.output_tokens,
                    res.usage.cost.unwrap_or(0.0),
                    res.latency_ms,
                )
            }
            other => (
                Vec::new(),
                false,
                Some(format!("{other:?}")),
                false,
                0,
                0,
                0.0,
                0,
            ),
        };
        total_cost += cost_usd;
        let mut combined_set: BTreeSet<String> = det_ids.iter().cloned().collect();
        for id in &clairic_ids {
            combined_set.insert(id.clone());
        }
        let combined_ids: Vec<String> = combined_set.into_iter().collect();
        items.push(EvalItemResult {
            id: case.id.to_owned(),
            expected_ids: case.expected_ids.into_iter().map(str::to_owned).collect(),
            deterministic_ids: det_ids,
            clairic_ids,
            combined_ids,
            clairic_ok,
            clairic_error,
            truncated,
            input_tokens,
            output_tokens,
            cost_usd,
            latency_ms,
        });
    }

    assert!(total_cost < 1.0, "live spend {total_cost} exceeded $1.00");
    let artifact = EvalArtifact {
        model: "@cf/cloudflare/clairic".into(),
        corpus: "fixtures/facts (16 labelled synthetic sessions)".into(),
        items,
    };
    let path = results_path();
    std::fs::write(&path, serde_json::to_string_pretty(&artifact).unwrap()).unwrap();
    println!(
        "Wrote {} items to {}; total_cost=${total_cost:.6}",
        artifact.items.len(),
        path.display()
    );
}

#[test]
fn offline_recompute_clairic_eval_metrics() {
    let path = results_path();
    if !path.exists() {
        // Before live recording, still verify deterministic extraction on eval_corpus.
        let det_items: Vec<EvalItemResult> = eval_corpus()
            .into_iter()
            .map(|case| {
                let obs = observe::observe(&case.session);
                let det_ids: Vec<String> = facts::extract::extract(&obs)
                    .into_iter()
                    .map(|c| c.id)
                    .collect();
                EvalItemResult {
                    id: case.id.to_owned(),
                    expected_ids: case.expected_ids.into_iter().map(str::to_owned).collect(),
                    deterministic_ids: det_ids.clone(),
                    clairic_ids: Vec::new(),
                    combined_ids: det_ids,
                    clairic_ok: false,
                    clairic_error: None,
                    truncated: false,
                    input_tokens: 0,
                    output_tokens: 0,
                    cost_usd: 0.0,
                    latency_ms: 0,
                }
            })
            .collect();
        let det = compute_metrics(&det_items, |i| &i.deterministic_ids);
        assert!(
            det.tp > 0,
            "deterministic should match at least one positive case"
        );
        return;
    }

    let raw = std::fs::read_to_string(&path).unwrap();
    let artifact: EvalArtifact = serde_json::from_str(&raw).unwrap();
    assert_eq!(artifact.items.len(), 16);

    let det = compute_metrics(&artifact.items, |i| &i.deterministic_ids);
    let cla = compute_metrics(&artifact.items, |i| &i.clairic_ids);
    let comb = compute_metrics(&artifact.items, |i| &i.combined_ids);

    let total_cost: f64 = artifact.items.iter().map(|i| i.cost_usd).sum();
    let cost_per_100 = total_cost / artifact.items.len() as f64 * 100.0;
    let mut latencies: Vec<u64> = artifact
        .items
        .iter()
        .filter(|i| i.clairic_ok)
        .map(|i| i.latency_ms)
        .collect();
    latencies.sort_unstable();
    let p50 = percentile(&latencies, 0.50);
    let p95 = percentile(&latencies, 0.95);

    println!(
        "det: P={:.3} R={:.3} F1={:.3} (TP={} FP={} FN={})",
        det.precision, det.recall, det.f1, det.tp, det.fp, det.fn_
    );
    println!(
        "clairic: P={:.3} R={:.3} F1={:.3} (TP={} FP={} FN={})",
        cla.precision, cla.recall, cla.f1, cla.tp, cla.fp, cla.fn_
    );
    println!(
        "det+clairic: P={:.3} R={:.3} F1={:.3} (TP={} FP={} FN={})",
        comb.precision, comb.recall, comb.f1, comb.tp, comb.fp, comb.fn_
    );
    println!("cost_total=${total_cost:.6} cost_per_100=${cost_per_100:.6} p50={p50}ms p95={p95}ms");

    // Verify per-item deduplication invariant: combined == union(det, clairic)
    let mut expected_union = BTreeMap::new();
    for item in &artifact.items {
        let mut u: BTreeSet<&str> = item.deterministic_ids.iter().map(String::as_str).collect();
        for id in &item.clairic_ids {
            u.insert(id.as_str());
        }
        let actual: BTreeSet<&str> = item.combined_ids.iter().map(String::as_str).collect();
        expected_union.insert(item.id.as_str(), (u, actual));
    }
    for (id, (u, actual)) in expected_union {
        assert_eq!(u, actual, "combined_ids mismatch for {id}");
    }
}
