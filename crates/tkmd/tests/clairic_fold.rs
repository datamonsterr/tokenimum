#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::pedantic)]

mod common;

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use common::*;
use tkm_core::facts::{Candidate, FactSource, Family, Params, Scope, observe};
use tkm_core::model::{Call, CallOutcome, Host, StopReason, Timestamp};
use tkm_decide::api::{Answer, ClairicAnswer, Usage};
use tkm_decide::client::{
    ClairicOutcome, ClairicResult, DecideRequest, Decision, Outcome,
};
use tkm_proto::EventKind;
use tkmd::daemon::{Daemon, DaemonOptions};
use tkmd::decider::{BoxFuture, Decider};
use tkmd::settings::{FixedSettings, Settings};

struct ClairicTestDecider {
    clairic_calls: AtomicUsize,
    filter_calls: AtomicUsize,
    clairic_answers: BTreeMap<String, ClairicAnswer>,
    stable: f64,
    safe: f64,
}

impl ClairicTestDecider {
    fn new(clairic_answers: BTreeMap<String, ClairicAnswer>, stable: f64, safe: f64) -> Arc<Self> {
        Arc::new(Self {
            clairic_calls: AtomicUsize::new(0),
            filter_calls: AtomicUsize::new(0),
            clairic_answers,
            stable,
            safe,
        })
    }
}

impl Decider for ClairicTestDecider {
    fn decide(&self, request: DecideRequest) -> BoxFuture<'_, Outcome> {
        self.filter_calls.fetch_add(1, Ordering::SeqCst);
        let answers = request
            .questions
            .keys()
            .map(|k| {
                let noul = if k.starts_with("stable_") {
                    self.stable
                } else if k.starts_with("safe_") {
                    self.safe
                } else {
                    0.0
                };
                (k.clone(), Answer::Noul { noul })
            })
            .collect();
        Box::pin(async move {
            Outcome::Decision(Decision {
                model_version: MODEL.into(),
                requested_model: MODEL.into(),
                provider: Some("cloudflare".into()),
                answers,
                usage: Usage {
                    input_tokens: 50,
                    output_tokens: 0,
                    cost: Some(0.00001),
                },
                latency_ms: 10,
                cached: false,
            })
        })
    }

    fn extract_clairic(
        &self,
        _request: tkm_decide::client::ExtractRequest,
    ) -> BoxFuture<'_, ClairicOutcome> {
        self.clairic_calls.fetch_add(1, Ordering::SeqCst);
        let answers = self.clairic_answers.clone();
        Box::pin(async move {
            ClairicOutcome::Extracted(ClairicResult {
                model_version: "clairic-27b".into(),
                requested_model: "@cf/cloudflare/clairic".into(),
                answers,
                truncated: false,
                usage: Usage {
                    input_tokens: 100,
                    output_tokens: 10,
                    cost: Some(0.000024),
                },
                latency_ms: 25,
            })
        })
    }
}

fn transcript_file(dir: &Path, session_id: &str, commands: &[(&str, i32, &str)]) -> String {
    let path = dir.join(format!("{session_id}.jsonl"));
    let mut lines = Vec::new();
    for (cmd, exit, output) in commands {
        let entry = serde_json::json!({
            "type": "assistant",
            "message": {
                "role": "assistant",
                "content": [{
                    "type": "tool_use",
                    "id": format!("call_{exit}_{}", lines.len()),
                    "name": "Bash",
                    "input": { "command": cmd }
                }]
            }
        });
        lines.push(entry.to_string());
        let result = serde_json::json!({
            "type": "user",
            "message": {
                "role": "user",
                "content": [{
                    "type": "tool_result",
                    "tool_use_id": format!("call_{exit}_{}", lines.len() - 1),
                    "is_error": *exit != 0,
                    "content": format!("exit code {exit}\n{output}")
                }]
            }
        });
        lines.push(result.to_string());
    }
    std::fs::write(&path, lines.join("\n")).unwrap();
    path.to_string_lossy().into_owned()
}

fn fold_session(daemon: &Daemon, transcript: &str, session_id: &str) {
    let mut start = fixture("SessionStart");
    start["session_id"] = serde_json::json!(session_id);
    start["transcript_path"] = serde_json::json!(transcript);
    let mut end = fixture("SessionEnd");
    end["session_id"] = serde_json::json!(session_id);
    end["transcript_path"] = serde_json::json!(transcript);
    tokio::runtime::Handle::current().block_on(async {
        daemon.handle(request(EventKind::SessionStart, start)).await;
        daemon.handle(request(EventKind::SessionEnd, end)).await;
        daemon.settle().await;
    });
}

#[tokio::test]
async fn clairic_feature_off_makes_no_call() {
    let env = Env::new();
    let decider = ClairicTestDecider::new(
        BTreeMap::from([(
            "boundary_hosts".into(),
            ClairicAnswer {
                field_type: "list".into(),
                value: serde_json::json!(["blocked.example.com"]),
                valid: Some(true),
                complete: Some(true),
                p_null: Some(0.0),
                confidence: Some(0.9),
            },
        )]),
        0.9,
        0.95,
    );
    let mut settings = Settings::default();
    assert!(!settings.fact_extraction_model_enabled);
    let daemon = daemon_with(&env, settings, decider.clone());

    let log = transcript_file(
        env.dir.path(),
        "sess-off",
        &[("echo hello", 0, "hello")],
    );
    let mut start = fixture("SessionStart");
    start["session_id"] = serde_json::json!("sess-off");
    start["transcript_path"] = serde_json::json!(log);
    let mut end = fixture("SessionEnd");
    end["session_id"] = serde_json::json!("sess-off");
    end["transcript_path"] = serde_json::json!(log);
    daemon.handle(request(EventKind::SessionStart, start)).await;
    daemon.handle(request(EventKind::SessionEnd, end)).await;
    daemon.settle().await;

    assert_eq!(decider.clairic_calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn clairic_candidates_routed_through_fact_filter_and_never_bypass() {
    let env = Env::new();
    let answers = BTreeMap::from([(
        "boundary_hosts".into(),
        ClairicAnswer {
            field_type: "list".into(),
            value: serde_json::json!(["blocked.example.com"]),
            valid: Some(true),
            complete: Some(true),
            p_null: Some(0.0),
            confidence: Some(0.9),
        },
    )]);
    // Filter rejects: stable = 0.05 < t_low (0.3)
    let decider = ClairicTestDecider::new(answers, 0.05, 0.95);
    let mut settings = Settings::default();
    settings.fact_extraction_model_enabled = true;
    let daemon = daemon_with(&env, settings, decider.clone());
    // Seed qualified calibration for fact_filter so thresholds apply
    let store = env.store();
    store
        .upsert_calibration(&tkm_store::CalibrationRecord {
            model_version: MODEL.into(),
            purpose: "fact_filter".into(),
            thresholds: serde_json::json!({"t_low": 0.3, "t_high": 0.8}),
            sample_count: 50,
            updated_at: Timestamp(1),
        })
        .unwrap();

    let log = transcript_file(
        env.dir.path(),
        "sess-reject",
        &[("echo hello", 0, "hello")],
    );
    let mut start = fixture("SessionStart");
    start["session_id"] = serde_json::json!("sess-reject");
    start["transcript_path"] = serde_json::json!(log);
    let mut end = fixture("SessionEnd");
    end["session_id"] = serde_json::json!("sess-reject");
    end["transcript_path"] = serde_json::json!(log);
    daemon.handle(request(EventKind::SessionStart, start)).await;
    daemon.handle(request(EventKind::SessionEnd, end)).await;
    daemon.settle().await;

    assert_eq!(decider.clairic_calls.load(Ordering::SeqCst), 1);
    assert_eq!(decider.filter_calls.load(Ordering::SeqCst), 1);
    let facts = store
        .list_facts(&tkm_core::model::RepoKey(FIXTURE_REPO.into()), None)
        .unwrap();
    assert!(facts.is_empty(), "rejected Clairic candidate must not be stored");
}

#[tokio::test]
async fn clairic_dedupes_against_deterministic_facts_and_marks_source() {
    let env = Env::new();
    let answers = BTreeMap::from([
        (
            "form_repairs".into(),
            ClairicAnswer {
                field_type: "list".into(),
                value: serde_json::json!([{
                    "intent": "run_tests",
                    "bad_form": "pytest",
                    "good_form": "uv run pytest",
                    "error": "command_missing"
                }]),
                valid: Some(true),
                complete: Some(true),
                p_null: Some(0.0),
                confidence: Some(0.9),
            },
        ),
        (
            "boundary_hosts".into(),
            ClairicAnswer {
                field_type: "list".into(),
                value: serde_json::json!(["blocked.example.com"]),
                valid: Some(true),
                complete: Some(true),
                p_null: Some(0.0),
                confidence: Some(0.9),
            },
        ),
    ]);
    let decider = ClairicTestDecider::new(answers, 0.9, 0.95);
    let mut settings = Settings::default();
    settings.fact_extraction_model_enabled = true;
    let daemon = daemon_with(&env, settings, decider.clone());

    let log = transcript_file(
        env.dir.path(),
        "sess-dedupe",
        &[
            ("pytest", 127, "pytest: command not found"),
            ("uv run pytest", 0, "1 passed"),
        ],
    );
    let mut start = fixture("SessionStart");
    start["session_id"] = serde_json::json!("sess-dedupe");
    start["transcript_path"] = serde_json::json!(log);
    let mut end = fixture("SessionEnd");
    end["session_id"] = serde_json::json!("sess-dedupe");
    end["transcript_path"] = serde_json::json!(log);
    daemon.handle(request(EventKind::SessionStart, start)).await;
    daemon.handle(request(EventKind::SessionEnd, end)).await;
    daemon.settle().await;

    let store = env.store();
    let facts = store
        .list_facts(&tkm_core::model::RepoKey(FIXTURE_REPO.into()), None)
        .unwrap();
    let form_fact = facts
        .iter()
        .find(|f| f.fact_id == "form_repair:run_tests:pytest")
        .expect("deterministic form_repair fact should exist");
    assert_eq!(
        form_fact.text_params.get("source").and_then(|v| v.as_str()),
        Some("deterministic"),
        "deterministic fact must win dedupe over Clairic"
    );
    assert_eq!(form_fact.confirmations, 1, "must not double-count confirmations");

    let boundary_fact = facts
        .iter()
        .find(|f| f.fact_id == "boundary:fetch_remote")
        .expect("Clairic-only boundary fact should be stored");
    assert_eq!(
        boundary_fact.text_params.get("source").and_then(|v| v.as_str()),
        Some("clairic")
    );
}
