#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::{
    collections::{BTreeMap, VecDeque},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};
use tkm_decide::{
    api::{NoulCriteria, Question},
    budget::InMemoryLedger,
    cache::Purpose,
    chain::Clock,
    client::{
        CodeOnlyReason, DecideRequest, DecisionClient, HttpReply, NoDecisionReason, Outcome,
        Transport, TransportError,
    },
    config::{CloudflareConfig, DecideConfig, DecideProvider},
    key::{ApiKey, CloudflareCredentials, KeyError, load_cloudflare_credentials, load_key},
};

#[derive(Default)]
struct ManualClock(AtomicU64);
impl Clock for ManualClock {
    fn now_ms(&self) -> u64 {
        self.0.load(Ordering::Relaxed)
    }
}

#[derive(Default)]
struct FakeCf {
    scripts: Mutex<BTreeMap<String, VecDeque<Result<HttpReply, TransportError>>>>,
    calls: Mutex<Vec<(String, serde_json::Value)>>,
}

#[derive(Clone)]
struct FakeCfTransport(Arc<FakeCf>);

impl Transport for FakeCfTransport {
    fn post_decision(
        &self,
        key: &ApiKey,
        body: String,
    ) -> impl std::future::Future<Output = Result<HttpReply, TransportError>> + Send {
        self.post_model_decision(key, "unknown", body)
    }

    fn post_model_decision(
        &self,
        _key: &ApiKey,
        model: &str,
        body: String,
    ) -> impl std::future::Future<Output = Result<HttpReply, TransportError>> + Send {
        let json: serde_json::Value = serde_json::from_str(&body).unwrap();
        self.0.calls.lock().unwrap().push((model.to_owned(), json));
        let reply = self.0
            .scripts
            .lock()
            .unwrap()
            .get_mut(model)
            .and_then(VecDeque::pop_front)
            .unwrap_or_else(|| {
                Ok(HttpReply {
                    status: 200,
                    body: r#"{"success":true,"errors":[],"messages":[],"result":{"model":"clef-flash","answers":{"stuck":{"type":"noul","noul":0.95}},"usage":{"input_tokens":100,"output_tokens":0}}}"#.into(),
                })
            });
        std::future::ready(reply)
    }
}

fn noul_request(session_id: &str) -> DecideRequest {
    DecideRequest {
        purpose: Purpose::LoopGuard,
        session_id: session_id.into(),
        state: "{\"calls\":4}".into(),
        questions: BTreeMap::from([(
            "stuck".into(),
            Question::Noul {
                instructions: "Is the session stuck?".into(),
                criteria: Some(NoulCriteria {
                    when_true: "repeating failures".into(),
                    when_false: "making progress".into(),
                }),
            },
        )]),
    }
}

fn choice_request(session_id: &str) -> DecideRequest {
    DecideRequest {
        purpose: Purpose::Redirect,
        session_id: session_id.into(),
        state: "{\"calls\":4}".into(),
        questions: BTreeMap::from([(
            "redirect".into(),
            Question::Choice {
                instructions: "What should happen next?".into(),
                criteria: BTreeMap::from([
                    ("check_env".into(), "Inspect environment".into()),
                    ("revert".into(), "Revert edit".into()),
                ]),
            },
        )]),
    }
}

fn cf_key() -> ApiKey {
    load_key(
        Some("cf-test-secret-token".into()),
        std::path::Path::new(""),
        None,
    )
    .unwrap()
}

#[test]
fn default_provider_is_cloudflare_and_config_validates() {
    let cfg = DecideConfig::default();
    assert_eq!(cfg.backend, DecideProvider::Cloudflare);
    assert_eq!(cfg.cloudflare.flash_model, "@cf/cloudflare/clef-flash");
    assert_eq!(cfg.cloudflare.model, "@cf/cloudflare/clef");
    assert_eq!(cfg.cloudflare.clairic_model, "@cf/cloudflare/clairic");
    assert!(cfg.cloudflare.escalate_below.abs() < f64::EPSILON);
    assert!(cfg.validate().is_ok());

    let bad = DecideConfig {
        cloudflare: CloudflareConfig {
            escalate_below: 1.5,
            ..CloudflareConfig::default()
        },
        ..DecideConfig::default()
    };
    assert!(bad.validate().is_err());
}

fn temp_dir() -> std::path::PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let path = std::env::temp_dir().join(format!(
        "tkm-decide-cf-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&path).unwrap();
    path
}

#[test]
fn cloudflare_credentials_load_override_and_redact_token() {
    let dir = temp_dir();
    let path = dir.join("cloudflare.env");
    std::fs::write(
        &path,
        "CLOUDFLARE_ACCOUNT_ID=acct-from-file\nexport CLOUDFLARE_API_TOKEN='secret-token-value'\n",
    )
    .unwrap();

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        let err = load_cloudflare_credentials(None, None, &path).unwrap_err();
        assert!(matches!(err, KeyError::InsecurePermissions(_)));
        assert!(!format!("{err}").contains("secret-token-value"));
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }

    let creds: CloudflareCredentials =
        load_cloudflare_credentials(Some("acct-from-env".into()), None, &path).unwrap();
    assert_eq!(creds.account_id, "acct-from-env");
    assert_eq!(creds.token.expose_secret(), "secret-token-value");

    let dbg = format!("{creds:?}");
    assert!(!dbg.contains("secret-token-value"));
    assert!(dbg.contains("REDACTED"));

    let missing = load_cloudflare_credentials(None, None, &dir.join("nonexistent.env"));
    assert!(matches!(missing, Err(KeyError::Missing)));
}

#[tokio::test]
async fn cloudflare_request_shape_and_high_confidence_stays_on_flash() {
    let fake = Arc::new(FakeCf::default());
    let ledger = Arc::new(InMemoryLedger::default());
    let clock = Arc::new(ManualClock::default());
    let client = DecisionClient::new(
        DecideConfig::default(),
        Some(cf_key()),
        FakeCfTransport(fake.clone()),
        clock,
        ledger.clone(),
    );

    let outcome = client.decide(noul_request("sess-1")).await;
    let Outcome::Decision(decision) = outcome else {
        panic!("expected decision, got {outcome:?}");
    };
    assert_eq!(decision.requested_model, "@cf/cloudflare/clef-flash");
    assert_eq!(decision.provider.as_deref(), Some("cloudflare"));

    let calls = fake.calls.lock().unwrap();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, "@cf/cloudflare/clef-flash");
    assert_eq!(calls[0].1["model"], "clef-flash");
    assert!(calls[0].1.get("provider").is_none());
    assert!(calls[0].1.get("session_id").is_none());

    let rows = ledger.rows();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].provider.as_deref(), Some("cloudflare"));
    // 100 tokens * $0.038 / 1M = $0.0000038
    assert!((rows[0].cost_usd.unwrap() - 0.000_003_8).abs() < 1e-12);
}

#[tokio::test]
async fn cloudflare_escalates_to_clef_when_confidence_below_gate() {
    let fake = Arc::new(FakeCf::default());
    fake.scripts.lock().unwrap().insert(
        "@cf/cloudflare/clef-flash".into(),
        VecDeque::from([Ok(HttpReply {
            status: 200,
            // noul 0.55 => confidence |2*0.55 - 1| = 0.10 < 0.70
            body: r#"{"success":true,"errors":[],"messages":[],"result":{"model":"clef-flash","answers":{"stuck":{"type":"noul","noul":0.55}},"usage":{"input_tokens":1000,"output_tokens":0}}}"#.into(),
        })]),
    );
    fake.scripts.lock().unwrap().insert(
        "@cf/cloudflare/clef".into(),
        VecDeque::from([Ok(HttpReply {
            status: 200,
            body: r#"{"success":true,"errors":[],"messages":[],"result":{"model":"clef","answers":{"stuck":{"type":"noul","noul":0.92}},"usage":{"input_tokens":1000,"output_tokens":0}}}"#.into(),
        })]),
    );

    let ledger = Arc::new(InMemoryLedger::default());
    let cfg = DecideConfig {
        cloudflare: CloudflareConfig {
            escalate_below: 0.70,
            ..CloudflareConfig::default()
        },
        ..DecideConfig::default()
    };
    let client = DecisionClient::new(
        cfg,
        Some(cf_key()),
        FakeCfTransport(fake.clone()),
        Arc::new(ManualClock::default()),
        ledger.clone(),
    );

    let outcome = client.decide(noul_request("sess-2")).await;
    let Outcome::Decision(decision) = outcome else {
        panic!("expected escalated decision, got {outcome:?}");
    };
    assert_eq!(decision.requested_model, "@cf/cloudflare/clef");
    assert_eq!(decision.model_version, "clef");

    let calls = fake.calls.lock().unwrap();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0].0, "@cf/cloudflare/clef-flash");
    assert_eq!(calls[1].0, "@cf/cloudflare/clef");
    assert_eq!(calls[1].1["model"], "clef");

    let rows = ledger.rows();
    assert_eq!(rows.len(), 2);
    // flash: 1000 * 0.038 / 1e6 = 0.000038; clef: 1000 * 0.240 / 1e6 = 0.000240
    assert!((rows[0].cost_usd.unwrap() - 0.000_038).abs() < 1e-12);
    assert!((rows[1].cost_usd.unwrap() - 0.000_240).abs() < 1e-12);
}

#[tokio::test]
async fn cloudflare_escalates_choice_below_gate_and_rejects_blog_error_5006() {
    let fake = Arc::new(FakeCf::default());
    fake.scripts.lock().unwrap().insert(
        "@cf/cloudflare/clef-flash".into(),
        VecDeque::from([Ok(HttpReply {
            status: 200,
            body: r#"{"success":true,"result":{"model":"clef-flash","answers":{"redirect":{"type":"choice","choice":"check_env","probabilities":{"check_env":0.55,"revert":0.45},"confidence":0.45}},"usage":{"input_tokens":500,"output_tokens":0}}}"#.into(),
        })]),
    );
    fake.scripts.lock().unwrap().insert(
        "@cf/cloudflare/clef".into(),
        VecDeque::from([Ok(HttpReply {
            status: 200,
            body: r#"{"success":false,"errors":[{"code":5006,"message":"schema mismatch"}]}"#
                .into(),
        })]),
    );

    let ledger = Arc::new(InMemoryLedger::default());
    let cfg = DecideConfig {
        cloudflare: CloudflareConfig {
            escalate_below: 0.70,
            ..CloudflareConfig::default()
        },
        ..DecideConfig::default()
    };
    let client = DecisionClient::new(
        cfg,
        Some(cf_key()),
        FakeCfTransport(fake.clone()),
        Arc::new(ManualClock::default()),
        ledger,
    );

    let outcome = client.decide(choice_request("sess-3")).await;
    assert_eq!(
        outcome,
        Outcome::NoDecision(NoDecisionReason::RequestRejected)
    );
}

#[tokio::test]
async fn cloudflare_missing_key_and_daily_spend_cap_stop_requests() {
    let fake = Arc::new(FakeCf::default());
    let no_key_client = DecisionClient::new(
        DecideConfig::default(),
        None,
        FakeCfTransport(fake.clone()),
        Arc::new(ManualClock::default()),
        Arc::new(InMemoryLedger::default()),
    );
    assert_eq!(
        no_key_client.decide(noul_request("sess-4")).await,
        Outcome::CodeOnly(CodeOnlyReason::NoKey)
    );
    assert_eq!(fake.calls.lock().unwrap().len(), 0);

    let ledger = Arc::new(InMemoryLedger::default());
    let cfg = DecideConfig {
        daily_cap_usd: 0.000_003,
        ..DecideConfig::default()
    };
    let capped_client = DecisionClient::new(
        cfg,
        Some(cf_key()),
        FakeCfTransport(fake.clone()),
        Arc::new(ManualClock::default()),
        ledger,
    );
    // First call succeeds (costs 0.0000038 > daily_cap_usd 0.000003)
    assert!(matches!(
        capped_client.decide(noul_request("sess-5")).await,
        Outcome::Decision(_)
    ));
    // Second call is blocked by daily cap
    assert_eq!(
        capped_client.decide(noul_request("sess-6")).await,
        Outcome::CodeOnly(CodeOnlyReason::OverDaily)
    );
    assert_eq!(fake.calls.lock().unwrap().len(), 1);
}
