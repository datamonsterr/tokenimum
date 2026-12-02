//! Local Anthropic pass-through proxy and prompt-cache keep-alive engine (#40, ADR 0054).
//!
//! Binds `127.0.0.1` only. Forwards method, path, query, end-to-end headers, and body
//! byte-for-byte while streaming responses without buffering. Request bodies stay in memory
//! only (bounded by [`ProxyConfig::max_cache_bytes`]) and are never written to disk or logs.

use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::any;
use futures_util::stream;
use sha2::{Digest, Sha256};
use tkm_core::model::Usage;
use tkm_store::{
    KeepalivePingRecord, KeepaliveSavingRecord, KeepaliveSessionRecord, RoutingTurnRecord,
};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio::time::Instant;

use crate::daemon::Daemon;

/// Default maximum request body size accepted by the proxy (32 MiB).
pub const DEFAULT_MAX_BODY_BYTES: usize = 32 * 1024 * 1024;
/// Default maximum total memory for cached last-request payloads across sessions (64 MiB).
pub const DEFAULT_MAX_CACHE_BYTES: usize = 64 * 1024 * 1024;

const HOP_BY_HOP_HEADERS: &[&str] = &[
    "connection",
    "keep-alive",
    "proxy-authenticate",
    "proxy-authorization",
    "te",
    "trailers",
    "transfer-encoding",
    "upgrade",
];

/// Configuration for [`ProxyServer`].
#[derive(Debug, Clone, Copy)]
pub struct ProxyConfig {
    /// Maximum allowed incoming request body size in bytes.
    pub max_body_bytes: usize,
    /// Maximum total bytes of cached ping payloads retained in memory.
    pub max_cache_bytes: usize,
}

impl Default for ProxyConfig {
    fn default() -> Self {
        Self {
            max_body_bytes: DEFAULT_MAX_BODY_BYTES,
            max_cache_bytes: DEFAULT_MAX_CACHE_BYTES,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LoginKind {
    ApiKey,
    OAuthBearer,
    Unknown,
}

impl LoginKind {
    const fn as_str(self) -> &'static str {
        match self {
            Self::ApiKey => "api_key",
            Self::OAuthBearer => "oauth_bearer",
            Self::Unknown => "unknown",
        }
    }
}

struct CachedSession {
    host: String,
    model: String,
    generation: u64,
    ping_body: Bytes,
    ping_headers: Vec<(String, String)>,
    ttl: Duration,
    idle_since: Instant,
    last_seen_ms: i64,
    pings: i64,
    idle_period_pings: u64,
    idle_period_cost_usd: f64,
    idle_period_avoided_rewrite_usd: Option<f64>,
    last_ping_cost_usd: Option<f64>,
    last_ping_at: Option<Instant>,
    cancel: Option<oneshot::Sender<()>>,
}

#[derive(Default)]
struct SessionCache {
    sessions: HashMap<String, CachedSession>,
    total_bytes: usize,
    next_generation: u64,
    warned_oauth: HashSet<String>,
}

impl SessionCache {
    fn evict_to_fit(&mut self, incoming: usize, max_bytes: usize, keep_key: &str) {
        while self.total_bytes.saturating_add(incoming) > max_bytes {
            let oldest = self
                .sessions
                .iter()
                .filter(|(k, _)| k.as_str() != keep_key)
                .min_by_key(|(_, s)| s.last_seen_ms)
                .map(|(k, _)| k.clone());
            let Some(evict_key) = oldest else {
                break;
            };
            if let Some(mut removed) = self.sessions.remove(&evict_key) {
                self.total_bytes = self.total_bytes.saturating_sub(removed.ping_body.len());
                if let Some(cancel) = removed.cancel.take() {
                    let _ = cancel.send(());
                }
            }
        }
    }
}

enum DbWrite {
    Session(KeepaliveSessionRecord),
    Ping(KeepalivePingRecord),
    Saving(KeepaliveSavingRecord),
    RoutingTurn(RoutingTurnRecord),
    /// Close the queue, persist everything already enqueued, then acknowledge.
    Shutdown(oneshot::Sender<()>),
}

impl DbWrite {
    fn label(&self) -> &'static str {
        match self {
            Self::Session(_) => "keepalive session",
            Self::Ping(_) => "keepalive ping",
            Self::Saving(_) => "keepalive saving",
            Self::RoutingTurn(_) => "routing turn",
            Self::Shutdown(_) => "shutdown",
        }
    }
}

/// Delays between attempts to land one ledger write (the last attempt has no delay after it).
const DB_RETRY_DELAYS_MS: [u64; 6] = [20, 40, 80, 160, 320, 640];

/// Queue a ledger write; a closed queue is logged rather than silently dropped.
fn enqueue(daemon: &Daemon, tx: &mpsc::UnboundedSender<DbWrite>, op: DbWrite) {
    if let Err(error) = tx.send(op) {
        daemon.log_error(&format!(
            "proxy ledger write dropped: {} after writer shutdown",
            error.0.label()
        ));
    }
}

/// Apply one write, reusing `store` and reopening it through the daemon backing as needed.
fn apply_write(daemon: &Daemon, store: &mut Option<tkm_store::Store>, op: &DbWrite) {
    let mut last = String::new();
    for attempt in 0..=DB_RETRY_DELAYS_MS.len() {
        if store.is_none() {
            match daemon.backing.open() {
                Ok(opened) => *store = Some(opened),
                Err(error) => {
                    last = format!("open: {error}");
                    if !error.is_locked() {
                        break;
                    }
                }
            }
        }
        if let Some(conn) = store.as_ref() {
            let result = match op {
                DbWrite::Session(rec) => conn.upsert_keepalive_session(rec),
                DbWrite::Ping(rec) => conn.insert_keepalive_ping(rec),
                DbWrite::Saving(rec) => conn.insert_keepalive_saving(rec),
                DbWrite::RoutingTurn(rec) => conn.insert_routing_turn(rec),
                DbWrite::Shutdown(_) => return,
            };
            match result {
                Ok(()) => return,
                Err(error) => {
                    last = format!("write: {error}");
                    if !error.is_locked() {
                        // Possibly a broken connection: reopen for the next write.
                        *store = None;
                        break;
                    }
                }
            }
        }
        if let Some(delay) = DB_RETRY_DELAYS_MS.get(attempt) {
            std::thread::sleep(Duration::from_millis(*delay));
        }
    }
    daemon.log_error(&format!(
        "proxy ledger write failed: {} ({last})",
        op.label()
    ));
}

#[derive(Clone)]
struct ProxyState {
    daemon: Arc<Daemon>,
    client: reqwest::Client,
    config: ProxyConfig,
    cache: Arc<Mutex<SessionCache>>,
    router: Arc<crate::routing::RouterState>,
    db_tx: mpsc::UnboundedSender<DbWrite>,
}

/// Running local pass-through proxy server.
pub struct ProxyServer {
    addr: SocketAddr,
    stop: Option<oneshot::Sender<()>>,
    server_task: JoinHandle<()>,
    session_end_task: JoinHandle<()>,
    db_tx: mpsc::UnboundedSender<DbWrite>,
    cache: Arc<Mutex<SessionCache>>,
}

impl ProxyServer {
    /// Bind `127.0.0.1:<port>` and start the local pass-through proxy.
    ///
    /// # Errors
    /// Returns an error if `bind` is not IPv4 loopback, cannot bind, or the HTTP client fails.
    pub async fn start(
        daemon: Arc<Daemon>,
        bind: SocketAddr,
        config: ProxyConfig,
    ) -> Result<Self, String> {
        if bind.ip() != IpAddr::V4(Ipv4Addr::LOCALHOST) {
            return Err("proxy bind must be 127.0.0.1:<port>".to_owned());
        }
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| format!("proxy http client: {e}"))?;
        let listener = tokio::net::TcpListener::bind(bind)
            .await
            .map_err(|e| format!("proxy bind {bind}: {e}"))?;
        let addr = listener
            .local_addr()
            .map_err(|e| format!("proxy local_addr: {e}"))?;

        let cache = Arc::new(Mutex::new(SessionCache::default()));
        let (db_tx, mut db_rx) = mpsc::unbounded_channel::<DbWrite>();
        let writer_daemon = daemon.clone();
        // A plain thread, so an unfinished writer never blocks runtime teardown; it ends when
        // every sender is gone or on `Shutdown`.
        std::thread::spawn(move || {
            let mut store: Option<tkm_store::Store> = None;
            while let Some(op) = db_rx.blocking_recv() {
                if let DbWrite::Shutdown(done) = op {
                    // Refuse new writes, then persist what is already queued.
                    db_rx.close();
                    while let Ok(pending) = db_rx.try_recv() {
                        apply_write(&writer_daemon, &mut store, &pending);
                    }
                    let _ = done.send(());
                    return;
                }
                apply_write(&writer_daemon, &mut store, &op);
            }
        });
        let state = ProxyState {
            daemon: daemon.clone(),
            client,
            config,
            cache: cache.clone(),
            router: Arc::new(crate::routing::RouterState::new()),
            db_tx: db_tx.clone(),
        };
        let app = Router::new()
            .route("/{*path}", any(handle_proxy))
            .route("/", any(handle_proxy))
            .with_state(state.clone());

        let (stop_tx, stop_rx) = oneshot::channel();
        let server_task = tokio::spawn(async move {
            let _ = axum::serve(listener, app)
                .with_graceful_shutdown(async {
                    let _ = stop_rx.await;
                })
                .await;
        });

        let mut end_rx = daemon.subscribe_session_end();
        let end_state = state;
        let session_end_task = tokio::spawn(async move {
            while let Ok(session_id) = end_rx.recv().await {
                cancel_session_by_end(&end_state, &session_id);
            }
        });

        Ok(Self {
            addr,
            stop: Some(stop_tx),
            server_task,
            session_end_task,
            db_tx,
            cache,
        })
    }

    /// Bound local socket address.
    #[must_use]
    pub const fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// Number of sessions currently holding cached request payloads in memory.
    #[must_use]
    pub fn cached_session_count(&self) -> usize {
        self.cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .sessions
            .len()
    }

    /// Gracefully stop the proxy listener and cancel all active keep-alive timers.
    pub async fn shutdown(mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        self.session_end_task.abort();
        {
            let mut guard = self
                .cache
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            for (_, mut session) in guard.sessions.drain() {
                if let Some(cancel) = session.cancel.take() {
                    let _ = cancel.send(());
                }
            }
            guard.total_bytes = 0;
        }
        let _ = self.server_task.await;
        let (tx, rx) = oneshot::channel();
        if self.db_tx.send(DbWrite::Shutdown(tx)).is_ok() {
            let _ = rx.await;
        }
    }
}

fn cancel_session_by_end(state: &ProxyState, session_id: &str) {
    let removed = {
        let mut guard = state
            .cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let target_key = if guard.sessions.contains_key(session_id) {
            Some(session_id.to_owned())
        } else if guard.sessions.len() == 1 {
            guard
                .sessions
                .keys()
                .find(|k| k.starts_with("prefix-"))
                .cloned()
        } else {
            None
        };
        if let Some(key) = target_key
            && let Some(mut s) = guard.sessions.remove(&key)
        {
            guard.total_bytes = guard.total_bytes.saturating_sub(s.ping_body.len());
            if let Some(cancel) = s.cancel.take() {
                let _ = cancel.send(());
            }
            Some((key, s.host, s.ttl, s.pings, s.last_seen_ms))
        } else {
            None
        }
    };
    if let Some((key, host, ttl, pings, last_seen_ms)) = removed {
        record_session(
            state,
            KeepaliveSessionRecord {
                session_key: key,
                host,
                login_kind: LoginKind::ApiKey.as_str().to_owned(),
                status: "ended".to_owned(),
                reason: Some("session ended".to_owned()),
                ttl_seconds: i64::try_from(ttl.as_secs()).ok(),
                pings,
                last_seen_at: last_seen_ms,
                last_ping_at: None,
            },
        );
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_millis()).ok())
        .unwrap_or(0)
}

fn connection_hop_headers(headers: &HeaderMap) -> HashSet<String> {
    let mut set = HashSet::new();
    for val in headers.get_all("connection") {
        if let Ok(s) = val.to_str() {
            for part in s.split(',') {
                let name = part.trim().to_ascii_lowercase();
                if !name.is_empty() {
                    set.insert(name);
                }
            }
        }
    }
    set
}

fn is_hop_by_hop(name: &str, extra: &HashSet<String>) -> bool {
    let lower = name.to_ascii_lowercase();
    HOP_BY_HOP_HEADERS.contains(&lower.as_str()) || extra.contains(&lower)
}

fn detect_login(headers: &HeaderMap) -> (LoginKind, Option<&'static str>) {
    let has_api_key = headers
        .get("x-api-key")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|s| !s.trim().is_empty());
    let has_bearer = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|s| {
            let trimmed = s.trim_start();
            trimmed.len() >= 7 && trimmed[..7].eq_ignore_ascii_case("bearer ")
        });
    if has_api_key && !has_bearer {
        (LoginKind::ApiKey, None)
    } else if has_bearer {
        (
            LoginKind::OAuthBearer,
            Some("subscription login detected: run `tkm proxy disable claude`"),
        )
    } else {
        (
            LoginKind::Unknown,
            Some("Missing x-api-key header (unknown login type)"),
        )
    }
}

fn session_key_for(headers: &HeaderMap, body: &[u8]) -> String {
    if let Some(id) = headers
        .get("x-claude-code-session-id")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return id.to_owned();
    }
    let mut hasher = Sha256::new();
    if let Ok(val) = serde_json::from_slice::<serde_json::Value>(body) {
        if let Some(model) = val.get("model") {
            hasher.update(model.to_string().as_bytes());
        }
        if let Some(tools) = val.get("tools") {
            hasher.update(tools.to_string().as_bytes());
        }
        if let Some(system) = val.get("system") {
            hasher.update(system.to_string().as_bytes());
        }
        if let Some(messages) = val.get("messages").and_then(|m| m.as_array()) {
            let last_cached = messages
                .iter()
                .rposition(contains_cache_control)
                .unwrap_or(0);
            for msg in messages.iter().take(last_cached + 1) {
                hasher.update(msg.to_string().as_bytes());
            }
        }
    } else {
        hasher.update(body);
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(24);
    for byte in digest.iter().take(12) {
        use std::fmt::Write as _;
        let _ = write!(hex, "{byte:02x}");
    }
    format!("prefix-{hex}")
}

fn contains_cache_control(val: &serde_json::Value) -> bool {
    match val {
        serde_json::Value::Object(map) => {
            map.contains_key("cache_control") || map.values().any(contains_cache_control)
        }
        serde_json::Value::Array(arr) => arr.iter().any(contains_cache_control),
        _ => false,
    }
}

fn detect_ttl(val: &serde_json::Value) -> Duration {
    fn has_1h(v: &serde_json::Value) -> bool {
        match v {
            serde_json::Value::Object(map) => {
                if let Some(cc) = map.get("cache_control")
                    && cc.get("ttl").and_then(|t| t.as_str()) == Some("1h")
                {
                    return true;
                }
                map.values().any(has_1h)
            }
            serde_json::Value::Array(arr) => arr.iter().any(has_1h),
            _ => false,
        }
    }
    if has_1h(val) {
        Duration::from_secs(3600)
    } else {
        Duration::from_secs(300)
    }
}

fn extended_thinking_enabled(val: &serde_json::Value) -> bool {
    val.get("thinking")
        .and_then(|t| t.get("type"))
        .and_then(|t| t.as_str())
        .is_some_and(|kind| matches!(kind, "enabled" | "adaptive"))
}

fn record_session(state: &ProxyState, record: KeepaliveSessionRecord) {
    enqueue(&state.daemon, &state.db_tx, DbWrite::Session(record));
}

fn record_ping(state: &ProxyState, record: KeepalivePingRecord) {
    enqueue(&state.daemon, &state.db_tx, DbWrite::Ping(record));
}

fn record_saving(state: &ProxyState, record: KeepaliveSavingRecord) {
    enqueue(&state.daemon, &state.db_tx, DbWrite::Saving(record));
}

async fn handle_proxy(State(state): State<ProxyState>, req: Request) -> Response {
    let (parts, body) = req.into_parts();
    let Ok(bytes) = axum::body::to_bytes(body, state.config.max_body_bytes).await else {
        return (StatusCode::PAYLOAD_TOO_LARGE, "request body too large").into_response();
    };

    let settings = state.daemon.global_settings();
    let path_and_query = parts
        .uri
        .path_and_query()
        .map_or_else(|| parts.uri.path().to_owned(), |pq| pq.as_str().to_owned());
    let upstream_url = format!("{}{}", settings.anthropic_upstream, path_and_query);

    let extra_hop = connection_hop_headers(&parts.headers);
    let mut forward_headers = reqwest::header::HeaderMap::new();
    let mut ping_headers = Vec::new();
    for (name, value) in &parts.headers {
        let key = name.as_str();
        if is_hop_by_hop(key, &extra_hop)
            || key.eq_ignore_ascii_case("host")
            || key.eq_ignore_ascii_case("content-length")
        {
            continue;
        }
        if let (Ok(rname), Ok(rval)) = (
            reqwest::header::HeaderName::from_bytes(name.as_str().as_bytes()),
            reqwest::header::HeaderValue::from_bytes(value.as_bytes()),
        ) {
            forward_headers.append(rname, rval);
        }
        if let Ok(s) = value.to_str() {
            ping_headers.push((key.to_owned(), s.to_owned()));
        }
    }

    let is_messages_post = parts.method == axum::http::Method::POST
        && parts
            .uri
            .path()
            .trim_end_matches('/')
            .ends_with("/messages");

    let mut routing_eval: Option<(String, String, crate::routing::RouteEvaluation)> = None;
    let forward_bytes = if is_messages_post {
        let (login_kind, _) = detect_login(&parts.headers);
        let session_key = session_key_for(&parts.headers, &bytes);
        let host = settings
            .routing
            .hosts
            .first()
            .or_else(|| settings.keepalive_hosts.first())
            .cloned()
            .unwrap_or_else(|| "claude".to_owned());

        let evaluated = if login_kind == LoginKind::ApiKey && settings.routing_active() {
            let ttl = serde_json::from_slice::<serde_json::Value>(&bytes)
                .map_or(Duration::from_secs(300), |v| detect_ttl(&v));
            let eval = crate::routing::evaluate_request(
                &state.daemon,
                &state.router,
                &settings,
                &host,
                &session_key,
                &parts.headers,
                bytes,
                ttl,
            )
            .await;
            let body_out = eval.body.clone();
            if eval.should_record {
                routing_eval = Some((session_key, host, eval));
            }
            body_out
        } else {
            bytes
        };

        inspect_and_schedule(&state, &settings, &parts.headers, &evaluated, ping_headers);
        evaluated
    } else {
        bytes
    };

    let Ok(method) = reqwest::Method::from_bytes(parts.method.as_str().as_bytes()) else {
        return (StatusCode::BAD_REQUEST, "invalid method").into_response();
    };
    let upstream_resp = match state
        .client
        .request(method, &upstream_url)
        .headers(forward_headers)
        .body(forward_bytes)
        .send()
        .await
    {
        Ok(resp) => resp,
        Err(error) => {
            return (StatusCode::BAD_GATEWAY, format!("upstream error: {error}")).into_response();
        }
    };

    let status =
        StatusCode::from_u16(upstream_resp.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
    let mut resp_headers = HeaderMap::new();
    let resp_hop = {
        let mut set = HashSet::new();
        for val in upstream_resp.headers().get_all("connection") {
            if let Ok(s) = val.to_str() {
                for part in s.split(',') {
                    let n = part.trim().to_ascii_lowercase();
                    if !n.is_empty() {
                        set.insert(n);
                    }
                }
            }
        }
        set
    };
    for (name, value) in upstream_resp.headers() {
        let key = name.as_str();
        if is_hop_by_hop(key, &resp_hop) || key.eq_ignore_ascii_case("content-length") {
            continue;
        }
        if let (Ok(hname), Ok(hval)) = (
            HeaderName::from_bytes(key.as_bytes()),
            HeaderValue::from_bytes(value.as_bytes()),
        ) {
            resp_headers.append(hname, hval);
        }
    }

    let content_type = resp_headers
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let tracker = routing_eval
        .as_ref()
        .map(|_| crate::routing::UsageTracker::new(content_type.as_deref()));
    let stream_state = (
        upstream_resp,
        tracker,
        routing_eval,
        settings.pricing.clone(),
        state.db_tx.clone(),
        state.daemon.clone(),
    );
    let stream = stream::unfold(
        stream_state,
        |(mut resp, mut tracker, mut eval, pricing, db_tx, daemon)| async move {
            match resp.chunk().await {
                Ok(Some(chunk)) => {
                    if let Some(t) = tracker.as_mut() {
                        t.push(&chunk);
                    }
                    Some((
                        Ok::<Bytes, std::io::Error>(chunk),
                        (resp, tracker, eval, pricing, db_tx, daemon),
                    ))
                }
                Ok(None) => {
                    if let (Some(t), Some((session_key, host, ev))) = (tracker.take(), eval.take())
                    {
                        let realized_cost_usd = t.finish(&pricing, &ev.routed_model);
                        enqueue(
                            &daemon,
                            &db_tx,
                            DbWrite::RoutingTurn(RoutingTurnRecord {
                                session_key,
                                host,
                                original_model: ev.original_model,
                                routed_model: ev.routed_model,
                                decision: ev.decision,
                                confidence: ev.confidence,
                                estimated_saving_usd: ev.estimated_saving_usd,
                                realized_cost_usd,
                                routed_at: now_ms(),
                            }),
                        );
                    }
                    None
                }
                Err(err) => Some((
                    Err(std::io::Error::other(err.to_string())),
                    (resp, tracker, eval, pricing, db_tx, daemon),
                )),
            }
        },
    );
    let mut response = Response::new(Body::from_stream(stream));
    *response.status_mut() = status;
    *response.headers_mut() = resp_headers;
    response
}

fn inspect_and_schedule(
    state: &ProxyState,
    settings: &crate::settings::Settings,
    headers: &HeaderMap,
    body: &Bytes,
    ping_headers: Vec<(String, String)>,
) {
    let (login_kind, refusal_reason) = detect_login(headers);
    let session_key = session_key_for(headers, body);
    let seen_ms = now_ms();
    let host = settings
        .keepalive_hosts
        .first()
        .cloned()
        .unwrap_or_else(|| "claude".to_owned());

    if login_kind != LoginKind::ApiKey {
        cancel_existing_timer(&state.cache, &session_key);
        if login_kind == LoginKind::OAuthBearer {
            let first_warn = state
                .cache
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .warned_oauth
                .insert(session_key.clone());
            if first_warn {
                let msg = format!(
                    "proxy: subscription login detected for {host} ({session_key}); passing through without caching or keep-alive. Run `tkm proxy disable {host}`."
                );
                tracing::warn!("{msg}");
                state.daemon.log_error(&msg);
            }
        }
        record_session(
            state,
            KeepaliveSessionRecord {
                session_key,
                host,
                login_kind: login_kind.as_str().to_owned(),
                status: "refused".to_owned(),
                reason: refusal_reason.map(str::to_owned),
                ttl_seconds: None,
                pings: 0,
                last_seen_at: seen_ms,
                last_ping_at: None,
            },
        );
        return;
    }

    if !settings.proxy_active() {
        return;
    }

    let Ok(mut json) = serde_json::from_slice::<serde_json::Value>(body) else {
        return;
    };
    if extended_thinking_enabled(&json) {
        cancel_existing_timer(&state.cache, &session_key);
        record_session(
            state,
            KeepaliveSessionRecord {
                session_key,
                host,
                login_kind: LoginKind::ApiKey.as_str().to_owned(),
                status: "skipped".to_owned(),
                reason: Some(
                    "extended thinking enabled; cannot ping cheaply without invalidating cache"
                        .to_owned(),
                ),
                ttl_seconds: None,
                pings: 0,
                last_seen_at: seen_ms,
                last_ping_at: None,
            },
        );
        return;
    }

    let ttl = detect_ttl(&json);
    let model = json
        .get("model")
        .and_then(|v| v.as_str())
        .unwrap_or("unknown")
        .to_owned();
    if !settings.pricing.has_cache_price(&model) {
        cancel_existing_timer(&state.cache, &session_key);
        record_session(
            state,
            KeepaliveSessionRecord {
                session_key,
                host,
                login_kind: LoginKind::ApiKey.as_str().to_owned(),
                status: "skipped".to_owned(),
                reason: Some(format!("unknown model price for {model}")),
                ttl_seconds: i64::try_from(ttl.as_secs()).ok(),
                pings: 0,
                last_seen_at: seen_ms,
                last_ping_at: None,
            },
        );
        return;
    }
    if let Some(obj) = json.as_object_mut() {
        obj.insert("max_tokens".to_owned(), serde_json::json!(1));
        obj.insert("stream".to_owned(), serde_json::json!(false));
    }
    let Ok(ping_vec) = serde_json::to_vec(&json) else {
        return;
    };
    let ping_body = Bytes::from(ping_vec);
    if ping_body.len() > state.config.max_cache_bytes {
        return;
    }

    let (cancel_tx, cancel_rx) = oneshot::channel();
    let (generation, prior_pings, realized_saving) = {
        let mut guard = state
            .cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let old_len = guard
            .sessions
            .get(&session_key)
            .map_or(0, |s| s.ping_body.len());
        let old_pings = guard.sessions.get(&session_key).map_or(0, |s| s.pings);
        guard.total_bytes = guard.total_bytes.saturating_sub(old_len);
        guard.evict_to_fit(ping_body.len(), state.config.max_cache_bytes, &session_key);
        guard.next_generation = guard.next_generation.saturating_add(1);
        let generation = guard.next_generation;
        let mut realized = None;
        if let Some(mut old) = guard.sessions.remove(&session_key) {
            if let Some(c) = old.cancel.take() {
                let _ = c.send(());
            }
            if old.idle_period_pings > 0
                && old
                    .last_ping_at
                    .is_some_and(|t| Instant::now().saturating_duration_since(t) < old.ttl)
                && let Some(avoided) = old.idle_period_avoided_rewrite_usd
            {
                realized = Some(KeepaliveSavingRecord {
                    session_key: session_key.clone(),
                    host: old.host,
                    model: old.model,
                    avoided_rewrite_usd: avoided,
                    realized_at: seen_ms,
                });
            }
        }
        guard.total_bytes = guard.total_bytes.saturating_add(ping_body.len());
        guard.sessions.insert(
            session_key.clone(),
            CachedSession {
                host: host.clone(),
                model: model.clone(),
                generation,
                ping_body,
                ping_headers,
                ttl,
                idle_since: Instant::now(),
                last_seen_ms: seen_ms,
                pings: old_pings,
                idle_period_pings: 0,
                idle_period_cost_usd: 0.0,
                idle_period_avoided_rewrite_usd: None,
                last_ping_cost_usd: None,
                last_ping_at: None,
                cancel: Some(cancel_tx),
            },
        );
        (generation, old_pings, realized)
    };
    if let Some(saving) = realized_saving {
        record_saving(state, saving);
    }

    record_session(
        state,
        KeepaliveSessionRecord {
            session_key: session_key.clone(),
            host,
            login_kind: LoginKind::ApiKey.as_str().to_owned(),
            status: "active".to_owned(),
            reason: None,
            ttl_seconds: i64::try_from(ttl.as_secs()).ok(),
            pings: prior_pings,
            last_seen_at: seen_ms,
            last_ping_at: None,
        },
    );

    let timer_state = state.clone();
    tokio::spawn(run_keepalive_timer(
        timer_state,
        session_key,
        model,
        generation,
        ttl,
        cancel_rx,
    ));
}

fn cancel_existing_timer(cache: &Arc<Mutex<SessionCache>>, session_key: &str) {
    let mut guard = cache
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(mut old) = guard.sessions.remove(session_key) {
        guard.total_bytes = guard.total_bytes.saturating_sub(old.ping_body.len());
        if let Some(cancel) = old.cancel.take() {
            let _ = cancel.send(());
        }
    }
}

async fn run_keepalive_timer(
    state: ProxyState,
    session_key: String,
    model: String,
    generation: u64,
    ttl: Duration,
    mut cancel_rx: oneshot::Receiver<()>,
) {
    loop {
        let settings = state.daemon.global_settings();
        let delay = ttl
            .checked_sub(settings.keepalive_margin)
            .filter(|d| !d.is_zero())
            .unwrap_or_else(|| (ttl / 2).max(Duration::from_secs(1)));

        tokio::select! {
            _ = &mut cancel_rx => return,
            () = tokio::time::sleep(delay) => {}
        }

        let settings = state.daemon.global_settings();
        if !settings.proxy_active() {
            stop_session(
                &state,
                &session_key,
                generation,
                "stopped",
                "feature disabled",
            );
            return;
        }

        let snapshot = {
            let guard = state
                .cache
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let Some(session) = guard.sessions.get(&session_key) else {
                return;
            };
            if session.generation != generation {
                return;
            }
            (
                session.host.clone(),
                session.ping_body.clone(),
                session.ping_headers.clone(),
                session.idle_since,
                session.last_seen_ms,
                session.pings,
                session.idle_period_cost_usd,
                session.idle_period_avoided_rewrite_usd,
                session.last_ping_cost_usd,
            )
        };

        let (
            host,
            ping_body,
            ping_headers,
            idle_since,
            last_seen_ms,
            prior_pings,
            idle_period_cost_usd,
            idle_period_avoided_rewrite_usd,
            last_ping_cost_usd,
        ) = snapshot;
        if Instant::now().saturating_duration_since(idle_since) >= settings.keepalive_idle_limit {
            stop_session(
                &state,
                &session_key,
                generation,
                "idle_limit",
                "idle limit reached",
            );
            return;
        }
        if settings.keepalive_max_spend_ratio <= 0.0 {
            stop_session(
                &state,
                &session_key,
                generation,
                "spend_bound",
                "spend bound reached",
            );
            return;
        }
        if let (Some(avoided), Some(last_cost)) =
            (idle_period_avoided_rewrite_usd, last_ping_cost_usd)
            && idle_period_cost_usd + last_cost > settings.keepalive_max_spend_ratio * avoided
        {
            stop_session(
                &state,
                &session_key,
                generation,
                "spend_bound",
                "spend bound reached",
            );
            return;
        }

        let ping_url = format!("{}/v1/messages", settings.anthropic_upstream);
        let mut req = state.client.post(&ping_url).body(ping_body);
        for (k, v) in &ping_headers {
            if let (Ok(name), Ok(val)) = (
                reqwest::header::HeaderName::from_bytes(k.as_bytes()),
                reqwest::header::HeaderValue::from_str(v),
            ) {
                req = req.header(name, val);
            }
        }

        let resp = match req.send().await {
            Ok(r) if r.status().is_success() => r,
            Ok(r) => {
                let msg = format!("upstream status {}", r.status());
                stop_session(&state, &session_key, generation, "error", &msg);
                return;
            }
            Err(err) => {
                let msg = format!("upstream error: {err}");
                stop_session(&state, &session_key, generation, "error", &msg);
                return;
            }
        };

        let Ok(resp_bytes) = resp.bytes().await else {
            stop_session(
                &state,
                &session_key,
                generation,
                "error",
                "failed to read upstream ping response",
            );
            return;
        };

        let usage = serde_json::from_slice::<serde_json::Value>(&resp_bytes)
            .ok()
            .and_then(|v| v.get("usage").cloned())
            .unwrap_or_default();
        let input_tokens = usage
            .get("input_tokens")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0);
        let output_tokens = usage
            .get("output_tokens")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0);
        let cache_read_tokens = usage
            .get("cache_read_input_tokens")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0);
        let cache_write_tokens = usage
            .get("cache_creation_input_tokens")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0);

        let cost_usd = settings.pricing.price_usage(
            &model,
            Usage {
                input: input_tokens,
                output: output_tokens,
                cache_read: cache_read_tokens,
                cache_write: cache_write_tokens,
            },
        );
        let ttl_1h = ttl >= Duration::from_secs(3600);
        let avoided_rewrite_usd =
            settings
                .pricing
                .cache_rewrite_saving(&model, cache_read_tokens, ttl_1h);
        let pinged_at = now_ms();
        let ttl_secs = i64::try_from(ttl.as_secs()).unwrap_or(300);

        let new_pings = prior_pings.saturating_add(1);
        {
            let mut guard = state
                .cache
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(session) = guard.sessions.get_mut(&session_key)
                && session.generation == generation
            {
                session.pings = new_pings;
                session.idle_period_pings = session.idle_period_pings.saturating_add(1);
                if let Some(cost) = cost_usd {
                    session.idle_period_cost_usd += cost;
                }
                if let Some(avoided) = avoided_rewrite_usd {
                    session.idle_period_avoided_rewrite_usd = Some(avoided);
                }
                session.last_ping_cost_usd = cost_usd;
                session.last_ping_at = Some(Instant::now());
            }
        }

        record_ping(
            &state,
            KeepalivePingRecord {
                session_key: session_key.clone(),
                host: host.clone(),
                model: model.clone(),
                ttl_seconds: ttl_secs,
                input_tokens: i64::try_from(input_tokens).unwrap_or(i64::MAX),
                output_tokens: i64::try_from(output_tokens).unwrap_or(i64::MAX),
                cache_read_tokens: i64::try_from(cache_read_tokens).unwrap_or(i64::MAX),
                cache_write_tokens: i64::try_from(cache_write_tokens).unwrap_or(i64::MAX),
                cost_usd,
                avoided_rewrite_usd,
                pinged_at,
            },
        );
        record_session(
            &state,
            KeepaliveSessionRecord {
                session_key: session_key.clone(),
                host,
                login_kind: LoginKind::ApiKey.as_str().to_owned(),
                status: "active".to_owned(),
                reason: None,
                ttl_seconds: Some(ttl_secs),
                pings: new_pings,
                last_seen_at: last_seen_ms,
                last_ping_at: Some(pinged_at),
            },
        );
    }
}

fn stop_session(
    state: &ProxyState,
    session_key: &str,
    generation: u64,
    status: &str,
    reason: &str,
) {
    let removed = {
        let mut guard = state
            .cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let should_remove = guard
            .sessions
            .get(session_key)
            .is_some_and(|s| s.generation == generation);
        if should_remove {
            if let Some(s) = guard.sessions.remove(session_key) {
                guard.total_bytes = guard.total_bytes.saturating_sub(s.ping_body.len());
                Some((s.host, s.ttl, s.pings, s.last_seen_ms))
            } else {
                None
            }
        } else {
            None
        }
    };
    if let Some((host, ttl, pings, last_seen_ms)) = removed {
        record_session(
            state,
            KeepaliveSessionRecord {
                session_key: session_key.to_owned(),
                host,
                login_kind: LoginKind::ApiKey.as_str().to_owned(),
                status: status.to_owned(),
                reason: Some(reason.to_owned()),
                ttl_seconds: i64::try_from(ttl.as_secs()).ok(),
                pings,
                last_seen_at: last_seen_ms,
                last_ping_at: None,
            },
        );
    }
}
