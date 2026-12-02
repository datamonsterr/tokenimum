#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::pedantic)]

mod common;

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::any;
use common::*;
use tkm_core::ledger::{Price, PriceTable};
use tkm_proto::EventKind;
use tkm_store::Store;
use tkm_store::StoreError;
use tkmd::backing::{Backing, SqliteBacking};
use tkmd::daemon::DaemonOptions;
use tkmd::decider::NullDecider;
use tkmd::proxy::{ProxyConfig, ProxyServer};
use tkmd::settings::{FileSettings, FixedSettings, Settings};

#[derive(Clone)]
struct RecordedRequest {
    method: String,
    path_and_query: String,
    headers: BTreeMap<String, String>,
    body: Vec<u8>,
}

#[derive(Clone, Default)]
struct MockUpstreamState {
    requests: Arc<Mutex<Vec<RecordedRequest>>>,
    next_status: Arc<Mutex<Option<StatusCode>>>,
    sse_mode: Arc<Mutex<bool>>,
}

async fn mock_handler(
    State(state): State<MockUpstreamState>,
    method: axum::http::Method,
    uri: axum::http::Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let mut hdrs = BTreeMap::new();
    for (k, v) in &headers {
        if let Ok(s) = v.to_str() {
            hdrs.insert(k.as_str().to_ascii_lowercase(), s.to_owned());
        }
    }
    state.requests.lock().unwrap().push(RecordedRequest {
        method: method.to_string(),
        path_and_query: uri
            .path_and_query()
            .map_or_else(|| uri.path().to_owned(), |pq| pq.as_str().to_owned()),
        headers: hdrs,
        body: body.to_vec(),
    });

    if let Some(status) = *state.next_status.lock().unwrap() {
        return (status, "upstream error").into_response();
    }

    if *state.sse_mode.lock().unwrap() {
        let chunks = vec![
            Ok::<_, std::convert::Infallible>(Bytes::from(
                "event: message_start\ndata: {\"type\":\"message_start\"}\n\n",
            )),
            Ok(Bytes::from(
                "event: message_delta\ndata: {\"type\":\"message_delta\"}\n\n",
            )),
        ];
        let body = axum::body::Body::from_stream(futures_util::stream::iter(chunks));
        return Response::builder()
            .status(StatusCode::OK)
            .header("content-type", "text/event-stream")
            .header("x-upstream-custom", "preserved")
            .body(body)
            .unwrap();
    }

    let json = serde_json::json!({
        "id": "msg_1",
        "type": "message",
        "role": "assistant",
        "model": "claude-sonnet-4-6",
        "content": [{"type": "text", "text": "ok"}],
        "usage": {
            "input_tokens": 12,
            "output_tokens": 1,
            "cache_read_input_tokens": 100_000,
            "cache_creation_input_tokens": 0
        }
    });
    Response::builder()
        .status(StatusCode::OK)
        .header("content-type", "application/json")
        .header("x-upstream-custom", "preserved")
        .body(axum::body::Body::from(json.to_string()))
        .unwrap()
}

async fn start_mock_upstream() -> (SocketAddr, MockUpstreamState) {
    let state = MockUpstreamState::default();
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

fn base_settings(upstream: String) -> Settings {
    Settings {
        cache_keepalive_enabled: true,
        anthropic_upstream: upstream,
        keepalive_hosts: vec!["claude".to_owned()],
        keepalive_idle_limit: Duration::from_hours(3),
        keepalive_margin: Duration::from_secs(30),
        pricing: PriceTable {
            models: [(
                "claude-sonnet-4-6".to_owned(),
                Price {
                    input: 3.0,
                    output: 15.0,
                    cache_read: Some(0.3),
                    cache_write: Some(3.75),
                },
            )]
            .into_iter()
            .collect(),
        },
        ..Settings::default()
    }
}

fn sample_message_body(marker: &str, ttl: Option<&str>, thinking: bool) -> Vec<u8> {
    let cache_control = match ttl {
        Some(t) => serde_json::json!({"type": "ephemeral", "ttl": t}),
        None => serde_json::json!({"type": "ephemeral"}),
    };
    let mut val = serde_json::json!({
        "model": "claude-sonnet-4-6",
        "max_tokens": 4096,
        "stream": true,
        "system": [{"type": "text", "text": marker, "cache_control": cache_control}],
        "tools": [{"name": "bash", "description": "run", "input_schema": {"type": "object"}}],
        "messages": [{"role": "user", "content": "hello"}]
    });
    if thinking {
        val["thinking"] = serde_json::json!({"type": "enabled", "budget_tokens": 1024});
    }
    serde_json::to_vec(&val).unwrap()
}

#[tokio::test]
async fn forwards_byte_identically_including_sse_and_strips_hop_by_hop_headers() {
    let (upstream_addr, upstream) = start_mock_upstream().await;
    *upstream.sse_mode.lock().unwrap() = true;

    let env = Env::new();
    let mut options = DaemonOptions::new(env.paths.clone());
    options.settings = Arc::new(FixedSettings::new(base_settings(format!(
        "http://{upstream_addr}"
    ))));
    options.decider = Arc::new(NullDecider);
    let daemon = tkmd::daemon::Daemon::new(options);

    let proxy = ProxyServer::start(
        daemon.clone(),
        "127.0.0.1:0".parse().unwrap(),
        ProxyConfig::default(),
    )
    .await
    .unwrap();
    let proxy_addr = proxy.addr();

    let payload = br#"{"exact":"bytes","unicode":"\u00e9"}"#;
    let client = reqwest::Client::new();
    let resp = client
        .post(format!("http://{proxy_addr}/v1/messages?beta=true"))
        .header("x-api-key", "sk-ant-test")
        .header("anthropic-version", "2023-06-01")
        .header("connection", "x-custom-hop, keep-alive")
        .header("x-custom-hop", "must-not-forward")
        .header("proxy-authorization", "secret")
        .header("x-end-to-end", "keep-me")
        .body(payload.to_vec())
        .send()
        .await
        .unwrap();

    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        resp.headers()
            .get("x-upstream-custom")
            .and_then(|v| v.to_str().ok()),
        Some("preserved")
    );
    let body_bytes = resp.bytes().await.unwrap();
    assert_eq!(
        body_bytes.as_ref(),
        b"event: message_start\ndata: {\"type\":\"message_start\"}\n\nevent: message_delta\ndata: {\"type\":\"message_delta\"}\n\n"
    );

    {
        let recorded = upstream.requests.lock().unwrap();
        assert_eq!(recorded.len(), 1);
        let req = &recorded[0];
        assert_eq!(req.method, "POST");
        assert_eq!(req.path_and_query, "/v1/messages?beta=true");
        assert_eq!(req.body, payload);
        assert_eq!(
            req.headers.get("x-end-to-end").map(String::as_str),
            Some("keep-me")
        );
        assert!(!req.headers.contains_key("x-custom-hop"));
        assert!(!req.headers.contains_key("proxy-authorization"));
        assert!(!req.headers.contains_key("connection"));
    }

    proxy.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn bearer_request_is_refused_and_never_pinged() {
    let (upstream_addr, upstream) = start_mock_upstream().await;
    let env = Env::new();
    let mut options = DaemonOptions::new(env.paths.clone());
    options.settings = Arc::new(FixedSettings::new(base_settings(format!(
        "http://{upstream_addr}"
    ))));
    options.decider = Arc::new(NullDecider);
    let daemon = tkmd::daemon::Daemon::new(options);
    daemon.start_workers();

    let proxy = ProxyServer::start(
        daemon.clone(),
        "127.0.0.1:0".parse().unwrap(),
        ProxyConfig::default(),
    )
    .await
    .unwrap();

    let client = reqwest::Client::new();
    let resp = client
        .post(format!("http://{}/v1/messages", proxy.addr()))
        .header("authorization", "Bearer oauth-sub-token")
        .header("x-claude-code-session-id", "sess-bearer-1")
        .body(sample_message_body("bearer-marker", None, false))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    tokio::time::advance(Duration::from_secs(600)).await;
    for _ in 0..20 {
        tokio::task::yield_now().await;
    }

    assert_eq!(
        upstream.requests.lock().unwrap().len(),
        1,
        "Bearer request must never trigger a keep-alive ping"
    );
    assert_eq!(
        proxy.cached_session_count(),
        0,
        "Bearer request must never be stored in memory"
    );

    proxy.shutdown().await;
    daemon.shutdown().await;

    let store = Store::open(&env.paths.db).unwrap();
    let sessions = store.list_keepalive_sessions().unwrap();
    let refused = sessions
        .iter()
        .find(|s| s.session_key == "sess-bearer-1")
        .expect("refused session recorded");
    assert_eq!(refused.status, "refused");
    assert!(
        refused.reason.as_deref().is_some_and(
            |r| r.contains("subscription login detected: run `tkm proxy disable claude`")
        ),
        "{:?}",
        refused.reason
    );
}

#[tokio::test(start_paused = true)]
async fn api_key_schedules_ping_resets_on_real_request_records_ledger_and_never_writes_body_to_disk()
 {
    let (upstream_addr, upstream) = start_mock_upstream().await;
    let env = Env::new();
    let mut options = DaemonOptions::new(env.paths.clone());
    options.settings = Arc::new(FixedSettings::new(base_settings(format!(
        "http://{upstream_addr}"
    ))));
    options.decider = Arc::new(NullDecider);
    let daemon = tkmd::daemon::Daemon::new(options);
    daemon.start_workers();

    let proxy = ProxyServer::start(
        daemon.clone(),
        "127.0.0.1:0".parse().unwrap(),
        ProxyConfig::default(),
    )
    .await
    .unwrap();

    let marker = "UNIQUE_BODY_MARKER_DO_NOT_PERSIST_42";
    let client = reqwest::Client::new();

    // First real request (5m TTL, margin 30s -> ping at 270s)
    let resp = client
        .post(format!("http://{}/v1/messages", proxy.addr()))
        .header("x-api-key", "sk-ant-test")
        .header("x-claude-code-session-id", "sess-api-1")
        .body(sample_message_body(marker, None, false))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    // Advance 200s: not yet 270s, no ping yet. Send a second real request to reset timer.
    tokio::time::advance(Duration::from_secs(200)).await;
    tokio::task::yield_now().await;
    assert_eq!(upstream.requests.lock().unwrap().len(), 1);

    let resp2 = client
        .post(format!("http://{}/v1/messages", proxy.addr()))
        .header("x-api-key", "sk-ant-test")
        .header("x-claude-code-session-id", "sess-api-1")
        .body(sample_message_body(marker, None, false))
        .send()
        .await
        .unwrap();
    assert_eq!(resp2.status(), StatusCode::OK);
    assert_eq!(upstream.requests.lock().unwrap().len(), 2);

    // Advance 100s (total 300s since first, 100s since second): must NOT have pinged because timer reset!
    tokio::time::advance(Duration::from_secs(100)).await;
    tokio::task::yield_now().await;
    assert_eq!(
        upstream.requests.lock().unwrap().len(),
        2,
        "real request must reset the keep-alive timer"
    );

    // Advance another 180s (total 280s since second >= 270s): ping fires!
    tokio::time::advance(Duration::from_secs(180)).await;
    for _ in 0..20 {
        tokio::task::yield_now().await;
        if upstream.requests.lock().unwrap().len() >= 3 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    let reqs = upstream.requests.lock().unwrap().clone();
    assert_eq!(reqs.len(), 3, "keep-alive ping must fire before 5m TTL");
    let ping_json: serde_json::Value = serde_json::from_slice(&reqs[2].body).unwrap();
    assert_eq!(ping_json["max_tokens"], 1);
    assert_eq!(ping_json["stream"], false);
    assert_eq!(ping_json["model"], "claude-sonnet-4-6");
    assert_eq!(ping_json["system"][0]["text"], marker);

    // Before a resuming real request, pings are pure cost (0 realized savings).
    {
        // The writer thread runs on real time: wait for the row, not for a fixed delay.
        let store = Store::open(&env.paths.db).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while store.keepalive_totals().unwrap().pings < 1 && std::time::Instant::now() < deadline {
            tokio::task::yield_now().await;
            std::thread::sleep(Duration::from_millis(5));
        }
        let before = store.keepalive_totals().unwrap();
        assert_eq!(before.pings, 1);
        assert!(before.gross_cost_usd > 0.0);
        assert_eq!(before.realized_saving_usd, 0.0);
        assert!(before.net_saving_usd < 0.0);
    }

    // Resuming real request arrives while cache is still warm -> realizes 1x saving!
    let resp3 = client
        .post(format!("http://{}/v1/messages", proxy.addr()))
        .header("x-api-key", "sk-ant-test")
        .header("x-claude-code-session-id", "sess-api-1")
        .body(sample_message_body(marker, None, false))
        .send()
        .await
        .unwrap();
    assert_eq!(resp3.status(), StatusCode::OK);
    for _ in 0..10 {
        tokio::task::yield_now().await;
        tokio::time::sleep(Duration::from_millis(1)).await;
    }

    proxy.shutdown().await;
    daemon.shutdown().await;

    // Verify ledger rows, realized saving, and net calculation
    let store = Store::open(&env.paths.db).unwrap();
    let totals = store.keepalive_totals().unwrap();
    assert_eq!(totals.pings, 1);
    assert!(totals.gross_cost_usd > 0.0);
    assert!(totals.realized_saving_usd > 0.0);
    assert!(
        (totals.net_saving_usd - (totals.realized_saving_usd - totals.gross_cost_usd)).abs() < 1e-9
    );
    assert!(totals.net_saving_usd > 0.0);

    // Verify body marker was NEVER written to any file under data/config/db dirs
    fn dir_contains_marker(dir: &std::path::Path, marker: &[u8]) -> bool {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return false;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                if dir_contains_marker(&path, marker) {
                    return true;
                }
            } else if let Ok(bytes) = std::fs::read(&path)
                && bytes.windows(marker.len()).any(|w| w == marker)
            {
                return true;
            }
        }
        false
    }
    assert!(
        !dir_contains_marker(&env.paths.data_dir, marker.as_bytes()),
        "request body marker must never be written to disk"
    );
    assert!(
        !dir_contains_marker(&env.paths.config_dir, marker.as_bytes()),
        "request body marker must never be written to disk"
    );
}

#[tokio::test(start_paused = true)]
async fn stops_at_idle_limit_and_skips_extended_thinking() {
    let (upstream_addr, upstream) = start_mock_upstream().await;
    let env = Env::new();
    let mut settings = base_settings(format!("http://{upstream_addr}"));
    settings.keepalive_idle_limit = Duration::from_secs(600); // 10 min limit
    let mut options = DaemonOptions::new(env.paths.clone());
    options.settings = Arc::new(FixedSettings::new(settings));
    options.decider = Arc::new(NullDecider);
    let daemon = tkmd::daemon::Daemon::new(options);
    daemon.start_workers();

    let proxy = ProxyServer::start(
        daemon.clone(),
        "127.0.0.1:0".parse().unwrap(),
        ProxyConfig::default(),
    )
    .await
    .unwrap();

    let client = reqwest::Client::new();
    // 1. Extended thinking request -> skipped
    let resp_think = client
        .post(format!("http://{}/v1/messages", proxy.addr()))
        .header("x-api-key", "sk-ant-test")
        .header("x-claude-code-session-id", "sess-think")
        .body(sample_message_body("think", None, true))
        .send()
        .await
        .unwrap();
    assert_eq!(resp_think.status(), StatusCode::OK);

    // 2. Normal request -> hits idle limit after 600s (at most 2 pings: at 270s and 540s, none at 810s)
    let resp_ok = client
        .post(format!("http://{}/v1/messages", proxy.addr()))
        .header("x-api-key", "sk-ant-test")
        .header("x-claude-code-session-id", "sess-idle")
        .body(sample_message_body("idle", None, false))
        .send()
        .await
        .unwrap();
    assert_eq!(resp_ok.status(), StatusCode::OK);

    for _ in 0..4 {
        tokio::time::advance(Duration::from_secs(275)).await;
        for _ in 0..10 {
            tokio::task::yield_now().await;
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    }

    // 2 initial requests + 2 pings (270s, 540s) = 4 total
    assert_eq!(upstream.requests.lock().unwrap().len(), 4);

    proxy.shutdown().await;
    daemon.shutdown().await;

    let store = Store::open(&env.paths.db).unwrap();
    let sessions = store.list_keepalive_sessions().unwrap();
    let think = sessions
        .iter()
        .find(|s| s.session_key == "sess-think")
        .unwrap();
    assert_eq!(think.status, "skipped");
    let idle = sessions
        .iter()
        .find(|s| s.session_key == "sess-idle")
        .unwrap();
    assert_eq!(idle.status, "idle_limit");
}

#[tokio::test(start_paused = true)]
async fn stops_on_session_end_and_feature_off_toggle() {
    let (upstream_addr, upstream) = start_mock_upstream().await;
    let env = Env::new();
    std::fs::create_dir_all(env.paths.global_config.parent().unwrap()).unwrap();
    std::fs::write(
        &env.paths.global_config,
        format!(
            "[features]\ncache_keepalive = true\n[proxy.anthropic]\nupstream = \"http://{upstream_addr}\"\n[keepalive]\nhosts = [\"claude\"]\n"
        ),
    )
    .unwrap();

    let mut options = DaemonOptions::new(env.paths.clone());
    options.settings = Arc::new(FileSettings::new(env.paths.clone(), Vec::new()));
    options.decider = Arc::new(NullDecider);
    let daemon = tkmd::daemon::Daemon::new(options);
    daemon.start_workers();

    let proxy = ProxyServer::start(
        daemon.clone(),
        "127.0.0.1:0".parse().unwrap(),
        ProxyConfig::default(),
    )
    .await
    .unwrap();

    let client = reqwest::Client::new();
    // Session A: will end via SessionEnd hook
    let _ = client
        .post(format!("http://{}/v1/messages", proxy.addr()))
        .header("x-api-key", "sk-ant-test")
        .header("x-claude-code-session-id", "sess-end-1")
        .body(sample_message_body("end-1", None, false))
        .send()
        .await
        .unwrap();

    let mut end_req = session_start();
    end_req.event = EventKind::SessionEnd;
    end_req.host_event = Some("SessionEnd".into());
    end_req.payload = serde_json::json!({
        "session_id": "sess-end-1",
        "cwd": env.dir.path().to_string_lossy(),
        "transcript_path": ""
    });
    daemon.handle(end_req).await;

    // Session B: will stop when feature is toggled off mid-session
    let _ = client
        .post(format!("http://{}/v1/messages", proxy.addr()))
        .header("x-api-key", "sk-ant-test")
        .header("x-claude-code-session-id", "sess-toggle-1")
        .body(sample_message_body("toggle-1", None, false))
        .send()
        .await
        .unwrap();

    std::fs::write(
        &env.paths.global_config,
        format!(
            "[features]\ncache_keepalive = false\n[proxy.anthropic]\nupstream = \"http://{upstream_addr}\"\n[keepalive]\nhosts = [\"claude\"]\n"
        ),
    )
    .unwrap();

    tokio::time::advance(Duration::from_secs(300)).await;
    for _ in 0..10 {
        tokio::task::yield_now().await;
        tokio::time::sleep(Duration::from_millis(1)).await;
    }

    assert_eq!(
        upstream.requests.lock().unwrap().len(),
        2,
        "neither ended session nor feature-off session may ping"
    );

    proxy.shutdown().await;
    daemon.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn spend_bound_stops_5m_ttl_early_and_lets_1h_ttl_run_to_idle_limit() {
    let (upstream_addr, upstream) = start_mock_upstream().await;
    let env = Env::new();
    let mut options = DaemonOptions::new(env.paths.clone());
    options.settings = Arc::new(FixedSettings::new(base_settings(format!(
        "http://{upstream_addr}"
    ))));
    options.decider = Arc::new(NullDecider);
    let daemon = tkmd::daemon::Daemon::new(options);
    daemon.start_workers();

    let proxy = ProxyServer::start(
        daemon.clone(),
        "127.0.0.1:0".parse().unwrap(),
        ProxyConfig::default(),
    )
    .await
    .unwrap();

    let client = reqwest::Client::new();
    // 5m TTL session: each ping costs ~$0.030045, avoided rewrite saving is $0.345.
    // max_spend_ratio = 0.5 -> bound = $0.1725 -> stops after 5 pings (~22.5 min) instead of ~40.
    let _ = client
        .post(format!("http://{}/v1/messages", proxy.addr()))
        .header("x-api-key", "sk-ant-test")
        .header("x-claude-code-session-id", "sess-5m-bound")
        .body(sample_message_body("5m", None, false))
        .send()
        .await
        .unwrap();

    // Advance 3 hours in 275s steps
    for _ in 0..40 {
        tokio::time::advance(Duration::from_secs(275)).await;
        for _ in 0..10 {
            tokio::task::yield_now().await;
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    }
    let count_5m = upstream.requests.lock().unwrap().len();
    assert_eq!(
        count_5m, 6,
        "1 real request + 5 pings before 0.5x spend bound stops 5m TTL"
    );

    // Now test 1h TTL session: ping every 59m30s (3570s), avoided rewrite saving is $0.570.
    // max_spend_ratio = 0.5 -> bound = $0.285 -> runs all 3 pings up to 3h idle limit.
    upstream.requests.lock().unwrap().clear();
    let _ = client
        .post(format!("http://{}/v1/messages", proxy.addr()))
        .header("x-api-key", "sk-ant-test")
        .header("x-claude-code-session-id", "sess-1h-idle")
        .body(sample_message_body("1h", Some("1h"), false))
        .send()
        .await
        .unwrap();

    for _ in 0..4 {
        tokio::time::advance(Duration::from_secs(3575)).await;
        for _ in 0..10 {
            tokio::task::yield_now().await;
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    }
    let count_1h = upstream.requests.lock().unwrap().len();
    assert_eq!(
        count_1h, 4,
        "1 real request + 3 pings (at ~59.5m, ~119m, ~178.5m) before 3h idle limit"
    );

    proxy.shutdown().await;
    daemon.shutdown().await;

    let store = Store::open(&env.paths.db).unwrap();
    let sessions = store.list_keepalive_sessions().unwrap();
    let s5m = sessions
        .iter()
        .find(|s| s.session_key == "sess-5m-bound")
        .unwrap();
    assert_eq!(s5m.status, "spend_bound");
    let s1h = sessions
        .iter()
        .find(|s| s.session_key == "sess-1h-idle")
        .unwrap();
    assert_eq!(s1h.status, "idle_limit");
}

#[tokio::test(start_paused = true)]
async fn unknown_model_price_is_skipped_and_header_absent_session_end_stops_pings() {
    let (upstream_addr, upstream) = start_mock_upstream().await;
    let env = Env::new();
    let mut options = DaemonOptions::new(env.paths.clone());
    options.settings = Arc::new(FixedSettings::new(base_settings(format!(
        "http://{upstream_addr}"
    ))));
    options.decider = Arc::new(NullDecider);
    let daemon = tkmd::daemon::Daemon::new(options);
    daemon.start_workers();

    let proxy = ProxyServer::start(
        daemon.clone(),
        "127.0.0.1:0".parse().unwrap(),
        ProxyConfig::default(),
    )
    .await
    .unwrap();

    let client = reqwest::Client::new();
    // 1. Unknown model price -> skipped, never pinged
    let unknown_body = serde_json::json!({
        "model": "claude-unpriced-test",
        "max_tokens": 100,
        "messages": [{"role": "user", "content": "hi"}]
    });
    let _ = client
        .post(format!("http://{}/v1/messages", proxy.addr()))
        .header("x-api-key", "sk-ant-test")
        .header("x-claude-code-session-id", "sess-unpriced")
        .body(unknown_body.to_string())
        .send()
        .await
        .unwrap();

    // 2. Priced model WITHOUT X-Claude-Code-Session-Id -> prefix-hash fallback, stopped by SessionEnd
    let _ = client
        .post(format!("http://{}/v1/messages", proxy.addr()))
        .header("x-api-key", "sk-ant-test")
        .body(sample_message_body("no-header", None, false))
        .send()
        .await
        .unwrap();
    for _ in 0..10 {
        tokio::task::yield_now().await;
        std::thread::sleep(Duration::from_millis(2));
    }

    let mut end_req = session_start();
    end_req.event = EventKind::SessionEnd;
    end_req.host_event = Some("SessionEnd".into());
    end_req.payload = serde_json::json!({
        "session_id": "hook-different-id",
        "cwd": env.dir.path().to_string_lossy(),
        "transcript_path": ""
    });
    daemon.handle(end_req).await;
    tokio::task::yield_now().await;

    tokio::time::advance(Duration::from_secs(300)).await;
    for _ in 0..10 {
        tokio::task::yield_now().await;
        tokio::time::sleep(Duration::from_millis(1)).await;
    }

    assert_eq!(
        upstream.requests.lock().unwrap().len(),
        2,
        "neither unpriced model nor prefix-hashed session after SessionEnd may ping"
    );

    proxy.shutdown().await;
    daemon.shutdown().await;

    let store = Store::open(&env.paths.db).unwrap();
    let sessions = store.list_keepalive_sessions().unwrap();
    let unpriced = sessions
        .iter()
        .find(|s| s.session_key == "sess-unpriced")
        .unwrap();
    assert_eq!(unpriced.status, "skipped");
    assert!(
        unpriced
            .reason
            .as_deref()
            .is_some_and(|r| r.contains("unknown model price"))
    );
    let prefix_sess = sessions
        .iter()
        .find(|s| s.session_key.starts_with("prefix-"))
        .unwrap();
    assert_eq!(prefix_sess.status, "ended");
}

/// Backing whose first `fail` opens report `Locked`, then opens the real database.
struct FlakyBacking {
    inner: SqliteBacking,
    fail: usize,
    opens: std::sync::atomic::AtomicUsize,
}

impl FlakyBacking {
    fn new(env: &Env, fail: usize) -> Arc<Self> {
        Arc::new(Self {
            inner: SqliteBacking::new(env.paths.db.clone()),
            fail,
            opens: std::sync::atomic::AtomicUsize::new(0),
        })
    }

    fn opens(&self) -> usize {
        self.opens.load(std::sync::atomic::Ordering::SeqCst)
    }
}

impl Backing for FlakyBacking {
    fn open(&self) -> Result<Store, StoreError> {
        let n = self.opens.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        if n < self.fail {
            Err(StoreError::Locked)
        } else {
            self.inner.open()
        }
    }
}

/// Sends one Bearer request through a proxy using `backing`, then shuts everything down.
async fn bearer_roundtrip(env: &Env, backing: Arc<dyn Backing>) {
    let (upstream_addr, _upstream) = start_mock_upstream().await;
    let mut options = DaemonOptions::new(env.paths.clone());
    options.settings = Arc::new(FixedSettings::new(base_settings(format!(
        "http://{upstream_addr}"
    ))));
    options.decider = Arc::new(NullDecider);
    options.backing = backing;
    let daemon = tkmd::daemon::Daemon::new(options);
    daemon.start_workers();
    let proxy = ProxyServer::start(
        daemon.clone(),
        "127.0.0.1:0".parse().unwrap(),
        ProxyConfig::default(),
    )
    .await
    .unwrap();
    let resp = reqwest::Client::new()
        .post(format!("http://{}/v1/messages", proxy.addr()))
        .header("authorization", "Bearer oauth-sub-token")
        .header("x-claude-code-session-id", "sess-flaky")
        .body(sample_message_body("flaky-marker", None, false))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    proxy.shutdown().await;
    daemon.shutdown().await;
}

#[tokio::test]
async fn ledger_write_survives_transient_lock_on_open() {
    let env = Env::new();
    let backing = FlakyBacking::new(&env, 3);
    bearer_roundtrip(&env, backing.clone()).await;
    let sessions = Store::open(&env.paths.db)
        .unwrap()
        .list_keepalive_sessions()
        .unwrap();
    assert!(
        sessions.iter().any(|s| s.session_key == "sess-flaky"),
        "row lost after transient lock; errors: {:?}",
        env.error_lines()
    );
    assert!(
        backing.opens() >= 4,
        "writer must retry through the daemon backing"
    );
}

#[tokio::test]
async fn ledger_write_that_cannot_land_is_logged() {
    let env = Env::new();
    let backing = FlakyBacking::new(&env, usize::MAX);
    bearer_roundtrip(&env, backing).await;
    let lines = env.error_lines();
    assert!(
        lines.iter().any(|l| l.contains("proxy ledger write")),
        "dropped write must be logged: {lines:?}"
    );
}
