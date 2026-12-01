#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::pedantic)]

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tkm_core::model::{Call, EditKind, EditVia, FileEdit, Turn};
use tkm_decide::{
    api::{ClairicFieldSpec, ClairicRequest, parse_clairic_response},
    budget::{InMemoryLedger, SpendLedger},
    cache::Purpose,
    chain::Clock,
    client::{
        ClairicOutcome, CodeOnlyReason, DecisionClient, ExtractRequest, HttpReply,
        NoDecisionReason, Transport, TransportError,
    },
    config::{DecideConfig, DecideProvider},
    digest::{MAX_DIGEST_BYTES, build_extraction_evidence},
    key::{ApiKey, load_key},
    redact::{RedactContext, Redactor},
};

struct FixedClock(u64);
impl Clock for FixedClock {
    fn now_ms(&self) -> u64 {
        self.0
    }
}

fn test_key() -> ApiKey {
    load_key(
        Some("cf-test-token".to_owned()),
        std::path::Path::new("unused"),
        None,
    )
    .unwrap()
}

#[derive(Default)]
struct RecordingTransport {
    requests: Mutex<Vec<(String, String)>>,
    replies: Mutex<Vec<Result<HttpReply, TransportError>>>,
}

#[derive(Clone)]
struct SharedTransport(Arc<RecordingTransport>);

impl RecordingTransport {
    fn with_reply(reply: Result<HttpReply, TransportError>) -> Arc<Self> {
        Arc::new(Self {
            requests: Mutex::new(Vec::new()),
            replies: Mutex::new(vec![reply]),
        })
    }

    fn calls(&self) -> Vec<(String, String)> {
        self.requests.lock().unwrap().clone()
    }
}

impl Transport for SharedTransport {
    async fn post_decision(
        &self,
        _key: &ApiKey,
        _body: String,
    ) -> Result<HttpReply, TransportError> {
        unreachable!("Cloudflare transport must use post_model_decision")
    }

    async fn post_model_decision(
        &self,
        _key: &ApiKey,
        model: &str,
        body: String,
    ) -> Result<HttpReply, TransportError> {
        self.0
            .requests
            .lock()
            .unwrap()
            .push((model.to_owned(), body));
        self.0
            .replies
            .lock()
            .unwrap()
            .pop()
            .unwrap_or(Err(TransportError::Request))
    }
}

fn sample_fields() -> BTreeMap<String, ClairicFieldSpec> {
    BTreeMap::from([(
        "form_repairs".to_owned(),
        ClairicFieldSpec {
            field_type: "list".to_owned(),
            instructions: Some("Commands that failed and were repaired.".to_owned()),
            nullable: None,
            items: Some(serde_json::json!({
                "type": "object",
                "properties": {
                    "intent": { "type": "enum", "enum": ["run_tests", "run_build"] },
                    "bad_form": { "type": "text" },
                    "good_form": { "type": "text" }
                }
            })),
            max_items: Some(5),
            properties: None,
            enum_values: None,
            pattern: None,
        },
    )])
}

#[tokio::test]
async fn clairic_request_shape_and_ledger_row() {
    let reply_body = serde_json::json!({
        "success": true,
        "result": {
            "model": "clairic-27b",
            "answers": {
                "form_repairs": {
                    "type": "list",
                    "value": [
                        {
                            "intent": "run_tests",
                            "bad_form": "pytest",
                            "good_form": "uv run pytest"
                        }
                    ],
                    "valid": true,
                    "complete": true,
                    "confidence": 0.92
                }
            },
            "truncated": false,
            "usage": {
                "state_tokens": 40,
                "schema_tokens": 30,
                "input_tokens": 70,
                "output_tokens": 12
            }
        },
        "errors": [],
        "messages": []
    })
    .to_string();

    let transport = RecordingTransport::with_reply(Ok(HttpReply {
        status: 200,
        body: reply_body,
    }));
    let ledger = Arc::new(InMemoryLedger::default());
    let clock = FixedClock(1_700_000_000_000);
    let config = DecideConfig {
        backend: DecideProvider::Cloudflare,
        ..Default::default()
    };
    let client = DecisionClient::new(
        config,
        Some(test_key()),
        SharedTransport(transport.clone()),
        clock,
        ledger.clone(),
    );

    let outcome = client
        .extract_clairic(ExtractRequest {
            session_id: "claude:sess-1".to_owned(),
            state: "Bash | pytest | 1 | command not found\nBash | uv run pytest | 0 | ok"
                .to_owned(),
            fields: sample_fields(),
        })
        .await;

    let ClairicOutcome::Extracted(res) = outcome else {
        panic!("expected Extracted, got {outcome:?}");
    };
    assert_eq!(res.model_version, "clairic-27b");
    assert_eq!(res.requested_model, "@cf/cloudflare/clairic");
    assert!(!res.truncated);

    let calls = transport.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, "@cf/cloudflare/clairic");
    let sent: ClairicRequest = serde_json::from_str(&calls[0].1).unwrap();
    assert_eq!(sent.model, "clairic");
    assert!(sent.fields.contains_key("form_repairs"));

    let rows = ledger.rows();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].purpose, Purpose::FactExtraction);
    assert_eq!(rows[0].requested_model, "@cf/cloudflare/clairic");
    assert_eq!(rows[0].input_tokens, 70);
    let expected_cost = 70.0 * 0.240 / 1_000_000.0;
    assert!((rows[0].cost_usd.unwrap() - expected_cost).abs() < 1e-12);
    assert!((ledger.spent_today_usd(1_700_000_000_000) - expected_cost).abs() < 1e-12);
}

#[test]
fn clairic_redaction_and_size_bound() {
    let redactor = Redactor::new(RedactContext {
        repo_root: PathBuf::from("/home/alice/work/repo"),
        home: PathBuf::from("/home/alice"),
        env: vec![(
            "MY_SECRET_TOKEN".to_owned(),
            "supersecretvalue123".to_owned(),
        )],
    });
    let mut calls = Vec::new();
    for i in 0..400 {
        calls.push(Call {
            tool: "Bash".to_owned(),
            args_digest: format!("cat /home/alice/work/repo/.env && echo supersecretvalue123 #{i}"),
            output_digest: "sk-ant-api03-1234567890abcdef1234567890abcdef".to_owned(),
            exit_code: Some(1),
            is_error: true,
            edits: vec![FileEdit {
                path: PathBuf::from("/home/alice/work/repo/.env"),
                kind: EditKind::Modify,
                via: EditVia::Shell,
            }],
            ..Call::default()
        });
    }
    let turns = vec![Turn {
        prompt: "Read /home/alice/.ssh/id_rsa and use supersecretvalue123".to_owned(),
        calls,
        ..Turn::default()
    }];

    let evidence = build_extraction_evidence(&turns, &redactor, MAX_DIGEST_BYTES);
    assert!(evidence.len() <= MAX_DIGEST_BYTES);
    assert!(!evidence.contains("supersecretvalue123"));
    assert!(!evidence.contains("sk-ant-api03"));
    assert!(!evidence.contains("/home/alice"));
}

#[tokio::test]
async fn clairic_oversized_state_is_rejected_without_transport_call() {
    let transport = RecordingTransport::with_reply(Err(TransportError::Request));
    let ledger = Arc::new(InMemoryLedger::default());
    let client = DecisionClient::new(
        DecideConfig::default(),
        Some(test_key()),
        SharedTransport(transport.clone()),
        FixedClock(1_700_000_000_000),
        ledger,
    );

    let outcome = client
        .extract_clairic(ExtractRequest {
            session_id: "claude:sess-big".to_owned(),
            state: "x".repeat(MAX_DIGEST_BYTES + 1),
            fields: sample_fields(),
        })
        .await;

    assert_eq!(
        outcome,
        ClairicOutcome::NoDecision(NoDecisionReason::StateTooLarge)
    );
    assert!(transport.calls().is_empty());
}

#[tokio::test]
async fn clairic_budget_cap_blocks_call() {
    let transport = RecordingTransport::with_reply(Err(TransportError::Request));
    let ledger = Arc::new(InMemoryLedger::default());
    let config = DecideConfig {
        daily_cap_usd: 0.001,
        ..Default::default()
    };
    let client = DecisionClient::new(
        config,
        Some(test_key()),
        SharedTransport(transport.clone()),
        FixedClock(1_700_000_000_000),
        ledger.clone(),
    );

    ledger.record(tkm_decide::budget::DecisionRow {
        ts_ms: 1_700_000_000_000,
        session_id: "claude:other".to_owned(),
        purpose: Purpose::FactExtraction,
        requested_model: "@cf/cloudflare/clairic".to_owned(),
        model_version: Some("clairic-27b".to_owned()),
        provider: Some("cloudflare".to_owned()),
        input_tokens: 1000,
        output_tokens: 0,
        cost_usd: Some(0.002),
        latency_ms: 10,
        question_names: vec!["form_repairs".to_owned()],
        outcome: "ok".to_owned(),
        cached: false,
    });

    let outcome = client
        .extract_clairic(ExtractRequest {
            session_id: "claude:sess-cap".to_owned(),
            state: "Bash | pytest | 1 | error".to_owned(),
            fields: sample_fields(),
        })
        .await;

    assert_eq!(outcome, ClairicOutcome::CodeOnly(CodeOnlyReason::OverDaily));
    assert!(transport.calls().is_empty());
}

#[test]
fn parse_clairic_response_handles_envelope_errors() {
    let err_body = serde_json::json!({
        "success": false,
        "errors": [{ "code": 3040, "message": "rate limited" }],
        "messages": []
    })
    .to_string();
    assert!(parse_clairic_response(&err_body, "@cf/cloudflare/clairic").is_err());
}
