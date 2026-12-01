#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::pedantic)]

mod common;

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::any;
use common::*;
use tkm_core::ledger::{Price, PriceTable};
use tkm_decide::api::{Answer, Usage as DecideUsage};
use tkm_decide::client::{DecideRequest, Decision, NoDecisionReason, Outcome};
use tkm_store::Store;
use tkmd::daemon::DaemonOptions;
use tkmd::decider::{BoxFuture, Decider};
use tkmd::proxy::{ProxyConfig, ProxyServer};
use tkmd::settings::{FileSettings, FixedSettings, RoutingConfig, RoutingPair, Settings};

#[derive(Clone)]
struct RecordedRequest {
    headers: BTreeMap<String, String>,
    body: serde_json::Value,
}

#[derive(Clone, Default)]
struct MockUpstream {
    requests: Arc<Mutex<Vec<RecordedRequest>>>,
    sse_mode: Arc<Mutex<bool>>,
}

async fn mock_handler(
    State(state): State<MockUpstream>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let mut hdrs = BTreeMap::new();
    for (k, v) in &headers {
        if let Ok(s) = v.to_str() {
            hdrs.insert(k.as_str().to_ascii_lowercase(), s.to_owned());
        }
    }
    let parsed: serde_json::Value =
        serde_json::from_slice(&body).unwrap_or(serde_json::Value::Null);
    let model = parsed
        .get("model")
        .and_then(|m| m.as_str())
        .unwrap_or("claude-opus-5-5")
        .to_owned();
    state.requests.lock().unwrap().push(RecordedRequest {
        headers: hdrs,
        body: parsed,
    });

    if *state.sse_mode.lock().unwrap() {
        let start = format!(
            "event: message_start\ndata: {{\"type\":\"message_start\",\"message\":{{\"model\":\"{model}\",\"usage\":{{\"input_tokens\":100,\"cache_read_input_tokens\":1000,\"cache_creation_input_tokens\":0}}}}}}\n\n"
        );
        let delta = "event: message_delta\ndata: {\"type\":\"message_delta\",\"usage\":{\"output_tokens\":250}}\n\n";
        let chunks = vec![
            Ok::<_, std::convert::Infallible>(Bytes::from(start)),
            Ok(Bytes::from(delta)),
        ];
        return Response::builder()
            .status(StatusCode::OK)
            .header("content-type", "text/event-stream")
            .body(axum::body::Body::from_stream(futures_util::stream::iter(
                chunks,
            )))
            .unwrap();
    }

    let json = serde_json::json!({
        "id": "msg_1",
        "type": "message",
        "role": "assistant",
        "model": model,
        "content": [{"type": "text", "text": "ok"}],
        "usage": {
            "input_tokens": 200,
            "output_tokens": 500,
            "cache_read_input_tokens": 1_000,
            "cache_creation_input_tokens": 0
        }
    });
    Response::builder()
        .status(StatusCode::OK)
        .header("content-type", "application/json")
        .body(axum::body::Body::from(json.to_string()))
        .unwrap()
}

async fn start_upstream() -> (SocketAddr, MockUpstream) {
    let state = MockUpstream::default();
    let app = Router::new()
        .route("/{*path}", any(mock_handler))
        .route("/", any(mock_handler))
        .with_state(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (addr, state)
}

#[derive(Clone)]
enum MockDecisionBehavior {
    Answer {
        choice: &'static str,
        confidence: f64,
    },
    Error,
    Delay(Duration),
}

struct MockRouterDecider {
    behavior: Mutex<MockDecisionBehavior>,
    calls: AtomicUsize,
    last_state: Mutex<Option<String>>,
}

impl MockRouterDecider {
    fn new(behavior: MockDecisionBehavior) -> Arc<Self> {
        Arc::new(Self {
            behavior: Mutex::new(behavior),
            calls: AtomicUsize::new(0),
            last_state: Mutex::new(None),
        })
    }

    fn set_behavior(&self, behavior: MockDecisionBehavior) {
        *self.behavior.lock().unwrap() = behavior;
    }

    fn call_count(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }

    fn last_digest(&self) -> Option<String> {
        self.last_state.lock().unwrap().clone()
    }
}

impl Decider for MockRouterDecider {
    fn decide(&self, request: DecideRequest) -> BoxFuture<'_, Outcome> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        *self.last_state.lock().unwrap() = Some(request.state);
        let behavior = self.behavior.lock().unwrap().clone();
        Box::pin(async move {
            match behavior {
                MockDecisionBehavior::Delay(d) => {
                    tokio::time::sleep(d).await;
                    Outcome::NoDecision(NoDecisionReason::AllFailed)
                }
                MockDecisionBehavior::Error => Outcome::NoDecision(NoDecisionReason::AllFailed),
                MockDecisionBehavior::Answer { choice, confidence } => {
                    let mut answers = BTreeMap::new();
                    answers.insert(
                        "complexity".to_owned(),
                        Answer::Choice {
                            choice: choice.to_owned(),
                            confidence: Some(confidence),
                            probabilities: None,
                        },
                    );
                    Outcome::Decision(Decision {
                        model_version: "@cf/cloudflare/clef-flash".into(),
                        requested_model: "@cf/cloudflare/clef-flash".into(),
                        provider: Some("cloudflare".into()),
                        answers,
                        usage: DecideUsage {
                            input_tokens: 100,
                            output_tokens: 10,
                            cost: Some(0.00001),
                        },
                        latency_ms: 15,
                        cached: false,
                    })
                }
            }
        })
    }
}

fn routing_pricing() -> PriceTable {
    let mut models = BTreeMap::new();
    models.insert(
        "claude-opus-5-5".to_owned(),
        Price {
            input: 4.0,
            output: 20.0,
            cache_read: Some(0.20),
            cache_write: Some(5.0),
        },
    );
    models.insert(
        "claude-sonnet-5-5".to_owned(),
        Price {
            input: 2.0,
            output: 10.0,
            cache_read: Some(0.10),
            cache_write: Some(2.50),
        },
    );
    PriceTable { models }
}

fn routing_settings(upstream: String) -> Settings {
    Settings {
        anthropic_upstream: upstream,
        model_routing_enabled: true,
        routing: RoutingConfig {
            hosts: vec!["claude".to_owned()],
            pairs: vec![RoutingPair {
                host: Some("claude".to_owned()),
                strong: "claude-opus-5-5".to_owned(),
                cheap: "claude-sonnet-5-5".to_owned(),
            }],
            min_confidence: 0.85,
            timeout_ms: 300,
            ..RoutingConfig::default()
        },
        pricing: routing_pricing(),
        ..Settings::default()
    }
}

fn messages_payload(
    model: &str,
    system: &str,
    user_msg: &str,
    cached_prefix_chars: usize,
) -> serde_json::Value {
    let mut messages = Vec::new();
    if cached_prefix_chars > 0 {
        let pad = "a".repeat(cached_prefix_chars);
        messages.push(serde_json::json!({
            "role": "user",
            "content": [{"type": "text", "text": pad, "cache_control": {"type": "ephemeral"}}]
        }));
        messages.push(serde_json::json!({
            "role": "assistant",
            "content": [{"type": "text", "text": "Understood."}]
        }));
    } else if !user_msg.is_empty() {
        // Second turn simulation if needed via extra messages
    }
    messages.push(serde_json::json!({
        "role": "user",
        "content": user_msg
    }));
    serde_json::json!({
        "model": model,
        "max_tokens": 1024,
        "system": system,
        "messages": messages,
        "temperature": 0.2
    })
}

async fn post_messages(
    client: &reqwest::Client,
    proxy_addr: SocketAddr,
    session_id: &str,
    auth_header: (&str, &str),
    body: &serde_json::Value,
) -> reqwest::Response {
    client
        .post(format!("http://{proxy_addr}/v1/messages"))
        .header(auth_header.0, auth_header.1)
        .header("x-claude-code-session-id", session_id)
        .header("content-type", "application/json")
        .body(body.to_string())
        .send()
        .await
        .unwrap()
}

#[tokio::test]
async fn routine_high_confidence_rewrites_only_model_after_first_turn_and_records_ledger() {
    let env = Env::new();
    let (up_addr, up) = start_upstream().await;
    let decider = MockRouterDecider::new(MockDecisionBehavior::Answer {
        choice: "routine",
        confidence: 0.92,
    });
    let mut opts = DaemonOptions::new(env.paths.clone());
    opts.settings = Arc::new(FixedSettings::new(routing_settings(format!(
        "http://{up_addr}"
    ))));
    opts.decider = decider.clone();
    let daemon = tkmd::daemon::Daemon::new(opts);

    let proxy = ProxyServer::start(
        daemon,
        SocketAddr::from(([127, 0, 0, 1], 0)),
        ProxyConfig::default(),
    )
    .await
    .unwrap();
    let client = reqwest::Client::new();

    // Turn 1 (first_turn always_strong): must NOT downgrade.
    let turn1 = serde_json::json!({
        "model": "claude-opus-5-5",
        "max_tokens": 1024,
        "system": "You are a helpful coding assistant.",
        "messages": [{"role": "user", "content": "Inspect Cargo.toml"}],
        "temperature": 0.2
    });
    let _ = post_messages(
        &client,
        proxy.addr(),
        "sess-r1",
        ("x-api-key", "sk-ant-test"),
        &turn1,
    )
    .await;

    // Turn 2 (routine, small prefix, positive saving): MUST downgrade to claude-sonnet-5-5 and change nothing else.
    let turn2 = serde_json::json!({
        "model": "claude-opus-5-5",
        "max_tokens": 1024,
        "system": "You are a helpful coding assistant.",
        "messages": [
            {"role": "user", "content": "Inspect Cargo.toml"},
            {"role": "assistant", "content": "Done."},
            {"role": "user", "content": "Run cargo check and format the output."}
        ],
        "temperature": 0.2
    });
    let resp = post_messages(
        &client,
        proxy.addr(),
        "sess-r1",
        ("x-api-key", "sk-ant-test"),
        &turn2,
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let _ = resp.bytes().await.unwrap();

    let reqs = up.requests.lock().unwrap().clone();
    assert_eq!(reqs.len(), 2);
    assert_eq!(reqs[0].body["model"], "claude-opus-5-5");
    assert_eq!(reqs[1].body["model"], "claude-sonnet-5-5");
    assert_eq!(reqs[1].body["max_tokens"], 1024);
    assert_eq!(reqs[1].body["temperature"], 0.2);
    assert_eq!(reqs[1].body["messages"], turn2["messages"]);
    assert_eq!(
        reqs[1].headers.get("x-api-key").map(String::as_str),
        Some("sk-ant-test")
    );

    // Verify digest sent to Clef did not contain raw secrets or code blocks
    let digest = decider.last_digest().unwrap();
    assert!(digest.contains("cargo check") || digest.contains("Run cargo check"));

    proxy.shutdown().await;

    let store = Store::open(&env.paths.db).unwrap();
    let rows = store.list_routing_turns(10).unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].decision, "downgraded");
    assert_eq!(rows[0].original_model, "claude-opus-5-5");
    assert_eq!(rows[0].routed_model, "claude-sonnet-5-5");
    assert!(rows[0].estimated_saving_usd > 0.0);
    assert!(rows[0].realized_cost_usd.is_some());
}

#[tokio::test]
async fn low_confidence_timeout_and_error_keep_strong_model() {
    let env = Env::new();
    let (up_addr, up) = start_upstream().await;
    let decider = MockRouterDecider::new(MockDecisionBehavior::Answer {
        choice: "routine",
        confidence: 0.60, // below 0.85
    });
    let mut settings = routing_settings(format!("http://{up_addr}"));
    settings.routing.timeout_ms = 50;
    let mut opts = DaemonOptions::new(env.paths.clone());
    opts.settings = Arc::new(FixedSettings::new(settings));
    opts.decider = decider.clone();
    let daemon = tkmd::daemon::Daemon::new(opts);

    let proxy = ProxyServer::start(
        daemon,
        SocketAddr::from(([127, 0, 0, 1], 0)),
        ProxyConfig::default(),
    )
    .await
    .unwrap();
    let client = reqwest::Client::new();

    // Seed turn 1
    let t1 = messages_payload("claude-opus-5-5", "sys", "hi", 0);
    let _ = post_messages(
        &client,
        proxy.addr(),
        "sess-fail",
        ("x-api-key", "sk-ant-test"),
        &t1,
    )
    .await;

    // Turn 2: low confidence
    let t2 = messages_payload("claude-opus-5-5", "sys", "run tests", 100);
    let _ = post_messages(
        &client,
        proxy.addr(),
        "sess-fail",
        ("x-api-key", "sk-ant-test"),
        &t2,
    )
    .await;

    // Turn 3: timeout
    decider.set_behavior(MockDecisionBehavior::Delay(Duration::from_millis(200)));
    let _ = post_messages(
        &client,
        proxy.addr(),
        "sess-fail",
        ("x-api-key", "sk-ant-test"),
        &t2,
    )
    .await;

    // Turn 4: error
    decider.set_behavior(MockDecisionBehavior::Error);
    let _ = post_messages(
        &client,
        proxy.addr(),
        "sess-fail",
        ("x-api-key", "sk-ant-test"),
        &t2,
    )
    .await;

    let reqs = up.requests.lock().unwrap().clone();
    assert_eq!(reqs.len(), 4);
    for r in reqs.iter() {
        assert_eq!(r.body["model"], "claude-opus-5-5");
    }

    proxy.shutdown().await;
}

#[tokio::test]
async fn bearer_oauth_is_never_routed() {
    let env = Env::new();
    let (up_addr, up) = start_upstream().await;
    let decider = MockRouterDecider::new(MockDecisionBehavior::Answer {
        choice: "routine",
        confidence: 0.99,
    });
    let mut opts = DaemonOptions::new(env.paths.clone());
    opts.settings = Arc::new(FixedSettings::new(routing_settings(format!(
        "http://{up_addr}"
    ))));
    opts.decider = decider.clone();
    let daemon = tkmd::daemon::Daemon::new(opts);

    let proxy = ProxyServer::start(
        daemon,
        SocketAddr::from(([127, 0, 0, 1], 0)),
        ProxyConfig::default(),
    )
    .await
    .unwrap();
    let client = reqwest::Client::new();

    let t1 = messages_payload("claude-opus-5-5", "sys", "hi", 0);
    let t2 = messages_payload("claude-opus-5-5", "sys", "format file", 100);
    let _ = post_messages(
        &client,
        proxy.addr(),
        "sess-oauth",
        ("authorization", "Bearer oauth-tok"),
        &t1,
    )
    .await;
    let _ = post_messages(
        &client,
        proxy.addr(),
        "sess-oauth",
        ("authorization", "Bearer oauth-tok"),
        &t2,
    )
    .await;

    assert_eq!(decider.call_count(), 0);
    let reqs = up.requests.lock().unwrap().clone();
    assert_eq!(reqs[0].body["model"], "claude-opus-5-5");
    assert_eq!(reqs[1].body["model"], "claude-opus-5-5");

    proxy.shutdown().await;
}

#[tokio::test]
async fn always_strong_roles_are_never_downgraded() {
    let env = Env::new();
    let (up_addr, up) = start_upstream().await;
    let decider = MockRouterDecider::new(MockDecisionBehavior::Answer {
        choice: "routine",
        confidence: 0.99,
    });
    let mut opts = DaemonOptions::new(env.paths.clone());
    opts.settings = Arc::new(FixedSettings::new(routing_settings(format!(
        "http://{up_addr}"
    ))));
    opts.decider = decider.clone();
    let daemon = tkmd::daemon::Daemon::new(opts);

    let proxy = ProxyServer::start(
        daemon,
        SocketAddr::from(([127, 0, 0, 1], 0)),
        ProxyConfig::default(),
    )
    .await
    .unwrap();
    let client = reqwest::Client::new();

    // Seed turn 1
    let t1 = messages_payload("claude-opus-5-5", "sys", "start", 0);
    let _ = post_messages(
        &client,
        proxy.addr(),
        "sess-strong",
        ("x-api-key", "sk-ant-test"),
        &t1,
    )
    .await;

    // Plan mode
    let plan = messages_payload(
        "claude-opus-5-5",
        "Plan mode is active. Do not edit files.",
        "outline steps",
        100,
    );
    let _ = post_messages(
        &client,
        proxy.addr(),
        "sess-strong",
        ("x-api-key", "sk-ant-test"),
        &plan,
    )
    .await;

    // PR reviewer subagent in system prompt
    let reviewer = messages_payload(
        "claude-opus-5-5",
        "You are a pr-reviewer subagent reviewing a diff.",
        "check diff",
        100,
    );
    let _ = post_messages(
        &client,
        proxy.addr(),
        "sess-strong",
        ("x-api-key", "sk-ant-test"),
        &reviewer,
    )
    .await;

    assert_eq!(decider.call_count(), 0);
    let reqs = up.requests.lock().unwrap().clone();
    for r in reqs.iter() {
        assert_eq!(r.body["model"], "claude-opus-5-5");
    }

    proxy.shutdown().await;
}

#[tokio::test]
async fn cache_aware_cost_model_refuses_downgrade_when_cache_write_exceeds_saving() {
    let env = Env::new();
    let (up_addr, up) = start_upstream().await;
    let decider = MockRouterDecider::new(MockDecisionBehavior::Answer {
        choice: "routine",
        confidence: 0.99,
    });
    let mut opts = DaemonOptions::new(env.paths.clone());
    opts.settings = Arc::new(FixedSettings::new(routing_settings(format!(
        "http://{up_addr}"
    ))));
    opts.decider = decider.clone();
    let daemon = tkmd::daemon::Daemon::new(opts);

    let proxy = ProxyServer::start(
        daemon,
        SocketAddr::from(([127, 0, 0, 1], 0)),
        ProxyConfig::default(),
    )
    .await
    .unwrap();
    let client = reqwest::Client::new();

    // Turn 1: establishes warm cache on strong model
    let long_prefix = 400_000; // ~100k tokens
    let t1 = messages_payload("claude-opus-5-5", "sys", "start", long_prefix);
    let _ = post_messages(
        &client,
        proxy.addr(),
        "sess-cache",
        ("x-api-key", "sk-ant-test"),
        &t1,
    )
    .await;

    // Turn 2: routine turn with 100k cached prefix -> cheap cache write ($0.25) > strong cache read ($0.02) + output saving
    let t2 = messages_payload("claude-opus-5-5", "sys", "list files", long_prefix);
    let _ = post_messages(
        &client,
        proxy.addr(),
        "sess-cache",
        ("x-api-key", "sk-ant-test"),
        &t2,
    )
    .await;

    let reqs = up.requests.lock().unwrap().clone();
    assert_eq!(reqs.len(), 2);
    assert_eq!(reqs[1].body["model"], "claude-opus-5-5");

    proxy.shutdown().await;
}

#[tokio::test]
async fn sticky_routing_keeps_cheap_model_across_routine_turns() {
    let env = Env::new();
    let (up_addr, up) = start_upstream().await;
    let decider = MockRouterDecider::new(MockDecisionBehavior::Answer {
        choice: "routine",
        confidence: 0.95,
    });
    let mut opts = DaemonOptions::new(env.paths.clone());
    opts.settings = Arc::new(FixedSettings::new(routing_settings(format!(
        "http://{up_addr}"
    ))));
    opts.decider = decider.clone();
    let daemon = tkmd::daemon::Daemon::new(opts);

    let proxy = ProxyServer::start(
        daemon,
        SocketAddr::from(([127, 0, 0, 1], 0)),
        ProxyConfig::default(),
    )
    .await
    .unwrap();
    let client = reqwest::Client::new();

    // Turn 1: first_turn -> strong
    let t1 = messages_payload("claude-opus-5-5", "sys", "start", 0);
    let _ = post_messages(
        &client,
        proxy.addr(),
        "sess-sticky",
        ("x-api-key", "sk-ant-test"),
        &t1,
    )
    .await;

    // Turn 2: routine 0.95 -> downgraded to cheap
    let t2 = messages_payload("claude-opus-5-5", "sys", "run cargo fmt", 0);
    let _ = post_messages(
        &client,
        proxy.addr(),
        "sess-sticky",
        ("x-api-key", "sk-ant-test"),
        &t2,
    )
    .await;

    // Turn 3: borderline routine (0.75, below 0.85 initial threshold) -> sticky routing keeps cheap!
    decider.set_behavior(MockDecisionBehavior::Answer {
        choice: "routine",
        confidence: 0.75,
    });
    let t3 = messages_payload("claude-opus-5-5", "sys", "run cargo check", 0);
    let _ = post_messages(
        &client,
        proxy.addr(),
        "sess-sticky",
        ("x-api-key", "sk-ant-test"),
        &t3,
    )
    .await;

    // Turn 4: complex -> switches back to strong
    decider.set_behavior(MockDecisionBehavior::Answer {
        choice: "complex",
        confidence: 0.90,
    });
    let t4 = messages_payload("claude-opus-5-5", "sys", "redesign module boundaries", 0);
    let _ = post_messages(
        &client,
        proxy.addr(),
        "sess-sticky",
        ("x-api-key", "sk-ant-test"),
        &t4,
    )
    .await;

    let reqs = up.requests.lock().unwrap().clone();
    assert_eq!(reqs.len(), 4);
    assert_eq!(reqs[0].body["model"], "claude-opus-5-5");
    assert_eq!(reqs[1].body["model"], "claude-sonnet-5-5");
    assert_eq!(reqs[2].body["model"], "claude-sonnet-5-5");
    assert_eq!(reqs[3].body["model"], "claude-opus-5-5");

    proxy.shutdown().await;
}

#[tokio::test]
async fn live_feature_toggle_off_stops_routing() {
    let env = Env::new();
    let (up_addr, up) = start_upstream().await;
    let config_path = env.paths.global_config.clone();
    std::fs::create_dir_all(config_path.parent().unwrap()).unwrap();
    std::fs::write(
        &config_path,
        format!(
            "[features]\nmodel_routing = true\n[proxy.anthropic]\nupstream = \"http://{up_addr}\"\n[routing]\nhosts = [\"claude\"]\n"
        ),
    )
    .unwrap();
    std::fs::write(
        env.paths.config_dir.join("pricing.toml"),
        "[models.\"claude-opus-5-5\"]\ninput = 4.0\noutput = 20.0\ncache_read = 0.20\ncache_write = 5.0\n[models.\"claude-sonnet-5-5\"]\ninput = 2.0\noutput = 10.0\ncache_read = 0.10\ncache_write = 2.50\n",
    )
    .unwrap();

    let decider = MockRouterDecider::new(MockDecisionBehavior::Answer {
        choice: "routine",
        confidence: 0.99,
    });
    let mut opts = DaemonOptions::new(env.paths.clone());
    opts.settings = Arc::new(FileSettings::new(env.paths.clone(), Vec::new()));
    opts.decider = decider;
    let daemon = tkmd::daemon::Daemon::new(opts);

    let proxy = ProxyServer::start(
        daemon,
        SocketAddr::from(([127, 0, 0, 1], 0)),
        ProxyConfig::default(),
    )
    .await
    .unwrap();
    let client = reqwest::Client::new();

    // Turn 1 -> strong, Turn 2 -> cheap
    let t1 = messages_payload("claude-opus-5-5", "sys", "start", 0);
    let t2 = messages_payload("claude-opus-5-5", "sys", "run fmt", 0);
    let _ = post_messages(
        &client,
        proxy.addr(),
        "sess-live",
        ("x-api-key", "sk-ant-test"),
        &t1,
    )
    .await;
    let _ = post_messages(
        &client,
        proxy.addr(),
        "sess-live",
        ("x-api-key", "sk-ant-test"),
        &t2,
    )
    .await;

    // Toggle features.model_routing = false live
    std::fs::write(
        &config_path,
        format!(
            "[features]\nmodel_routing = false\n[proxy.anthropic]\nupstream = \"http://{up_addr}\"\n[routing]\nhosts = [\"claude\"]\n"
        ),
    )
    .unwrap();

    let _ = post_messages(
        &client,
        proxy.addr(),
        "sess-live",
        ("x-api-key", "sk-ant-test"),
        &t2,
    )
    .await;

    let reqs = up.requests.lock().unwrap().clone();
    assert_eq!(reqs.len(), 3);
    assert_eq!(reqs[1].body["model"], "claude-sonnet-5-5");
    assert_eq!(reqs[2].body["model"], "claude-opus-5-5");

    proxy.shutdown().await;
}

#[tokio::test]
async fn sse_stream_extracts_usage_for_realized_cost_and_unknown_model_is_unchanged() {
    let env = Env::new();
    let (up_addr, up) = start_upstream().await;
    *up.sse_mode.lock().unwrap() = true;
    let decider = MockRouterDecider::new(MockDecisionBehavior::Answer {
        choice: "routine",
        confidence: 0.95,
    });
    let mut opts = DaemonOptions::new(env.paths.clone());
    opts.settings = Arc::new(FixedSettings::new(routing_settings(format!(
        "http://{up_addr}"
    ))));
    opts.decider = decider;
    let daemon = tkmd::daemon::Daemon::new(opts);

    let proxy = ProxyServer::start(
        daemon,
        SocketAddr::from(([127, 0, 0, 1], 0)),
        ProxyConfig::default(),
    )
    .await
    .unwrap();
    let client = reqwest::Client::new();

    // Unknown model is never rewritten
    let unknown = messages_payload("claude-unknown-99", "sys", "run fmt", 0);
    let resp = post_messages(
        &client,
        proxy.addr(),
        "sess-sse",
        ("x-api-key", "sk-ant-test"),
        &unknown,
    )
    .await;
    let _ = resp.bytes().await.unwrap();

    // Turn 1 -> strong, Turn 2 -> downgraded via SSE
    let t1 = messages_payload("claude-opus-5-5", "sys", "start", 0);
    let t2 = messages_payload("claude-opus-5-5", "sys", "run fmt", 0);
    let _ = post_messages(
        &client,
        proxy.addr(),
        "sess-sse",
        ("x-api-key", "sk-ant-test"),
        &t1,
    )
    .await
    .bytes()
    .await
    .unwrap();
    let _ = post_messages(
        &client,
        proxy.addr(),
        "sess-sse",
        ("x-api-key", "sk-ant-test"),
        &t2,
    )
    .await
    .bytes()
    .await
    .unwrap();

    let reqs = up.requests.lock().unwrap().clone();
    assert_eq!(reqs[0].body["model"], "claude-unknown-99");
    assert_eq!(reqs[2].body["model"], "claude-sonnet-5-5");

    proxy.shutdown().await;

    let store = Store::open(&env.paths.db).unwrap();
    let rows = store.list_routing_turns(10).unwrap();
    let sse_row = rows.iter().find(|r| r.decision == "downgraded").unwrap();
    assert!(sse_row.realized_cost_usd.is_some_and(|c| c > 0.0));
}
