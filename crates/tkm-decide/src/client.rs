//! Fail-open, budgeted Decisions client and injectable HTTP transport.
use crate::{
    api::{
        self, Answer, ClairicAnswer, ClairicFieldSpec, ClairicRequest, CloudflareParseError,
        CloudflareRequest, DecisionsRequest, DecisionsResponse, Question, Usage,
        cloudflare_model_id, cloudflare_model_selector, decision_confidence,
        parse_clairic_response, parse_cloudflare_response,
    },
    budget::{Budget, BudgetVerdict, DecisionRow, SpendLedger},
    cache::{DecisionCache, Purpose},
    chain::{Clock, ModelChain, is_non_retryable},
    config::{DecideConfig, DecideProvider},
    key::ApiKey,
};
use std::{collections::BTreeMap, future::Future, sync::Arc, time::Duration};
/// Status and unparsed body of a Decisions HTTP reply.
#[derive(Clone, Debug)]
pub struct HttpReply {
    /// HTTP status code.
    pub status: u16,
    /// UTF-8 response body, never logged by the client.
    pub body: String,
}
/// Safe transport error category; intentionally excludes remote data and secrets.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum TransportError {
    /// HTTP client setup failed.
    #[error("HTTP client initialization failed")]
    Initialization,
    /// Request could not be delivered.
    #[error("HTTP request failed")]
    Request,
    /// Response body could not be read.
    #[error("HTTP response body failed")]
    Body,
}
/// Transport seam for fixture-only tests.
pub trait Transport: Send + Sync {
    /// Post the already-serialized request body.
    ///
    /// # Errors
    /// Returns a safe transport category on delivery or body-read failure.
    fn post_decision(
        &self,
        key: &ApiKey,
        body: String,
    ) -> impl Future<Output = Result<HttpReply, TransportError>> + Send;

    /// Post a request body for a specific model (used by providers whose URL includes the model).
    ///
    /// # Errors
    /// Returns a safe transport category on delivery or body-read failure.
    fn post_model_decision(
        &self,
        key: &ApiKey,
        _model: &str,
        body: String,
    ) -> impl Future<Output = Result<HttpReply, TransportError>> + Send {
        self.post_decision(key, body)
    }
}
const DEFAULT_ENDPOINT: &str = "https://openrouter.ai/api/alpha/decisions";
const DEFAULT_CLOUDFLARE_ENDPOINT: &str =
    "https://api.cloudflare.com/client/v4/accounts/{account_id}/ai/run/{model}";
/// Production `reqwest` transport to `OpenRouter` or Cloudflare Workers AI.
pub struct HttpTransport {
    client: reqwest::Client,
    url: String,
    account_id: Option<String>,
}
impl HttpTransport {
    /// Construct the reusable HTTP client without panicking on setup failures.
    ///
    /// # Errors
    /// Returns `TransportError::Initialization` when client setup fails.
    pub fn new() -> Result<Self, TransportError> {
        Self::with_endpoint(DEFAULT_ENDPOINT)
    }

    /// Construct a client that posts to `endpoint` instead of the `OpenRouter` Decisions URL.
    ///
    /// The daemon uses this for local fake servers in tests (`TKM_DECIDE_ENDPOINT`).
    ///
    /// # Errors
    /// Returns `TransportError::Initialization` when client setup fails.
    pub fn with_endpoint(endpoint: &str) -> Result<Self, TransportError> {
        reqwest::Client::builder()
            .build()
            .map(|client| Self {
                client,
                url: endpoint.to_owned(),
                account_id: None,
            })
            .map_err(|_| TransportError::Initialization)
    }

    /// Construct a Cloudflare Workers AI transport for `account_id`.
    ///
    /// # Errors
    /// Returns `TransportError::Initialization` when client setup fails.
    pub fn cloudflare(account_id: String) -> Result<Self, TransportError> {
        Self::cloudflare_with_endpoint(account_id, DEFAULT_CLOUDFLARE_ENDPOINT)
    }

    /// Construct a Cloudflare Workers AI transport with a custom endpoint template.
    ///
    /// # Errors
    /// Returns `TransportError::Initialization` when client setup fails.
    pub fn cloudflare_with_endpoint(
        account_id: String,
        endpoint: &str,
    ) -> Result<Self, TransportError> {
        reqwest::Client::builder()
            .build()
            .map(|client| Self {
                client,
                url: endpoint.to_owned(),
                account_id: Some(account_id),
            })
            .map_err(|_| TransportError::Initialization)
    }

    fn url_for(&self, model: &str) -> String {
        match &self.account_id {
            Some(account_id) => self
                .url
                .replace("{account_id}", account_id)
                .replace("{model}", &cloudflare_model_id(model)),
            None => self.url.clone(),
        }
    }
}
impl Transport for HttpTransport {
    async fn post_decision(&self, key: &ApiKey, body: String) -> Result<HttpReply, TransportError> {
        self.post_model_decision(key, "", body).await
    }

    async fn post_model_decision(
        &self,
        key: &ApiKey,
        model: &str,
        body: String,
    ) -> Result<HttpReply, TransportError> {
        let url = self.url_for(model);
        let reply = self
            .client
            .post(&url)
            .bearer_auth(key.expose_secret())
            .header("Content-Type", "application/json")
            .body(body)
            .send()
            .await
            .map_err(|_| TransportError::Request)?;
        let status = reply.status().as_u16();
        let body = reply.text().await.map_err(|_| TransportError::Body)?;
        Ok(HttpReply { status, body })
    }
}
/// A single purpose's already-built, already-redacted state and questions.
#[derive(Clone, Debug)]
pub struct DecideRequest {
    /// Purpose determines cache expiry and ledger grouping.
    pub purpose: Purpose,
    /// Full local session identifier.
    pub session_id: String,
    /// Redacted UTF-8 application state.
    pub state: String,
    /// All questions to batch into a single request per model.
    pub questions: BTreeMap<String, Question>,
}
/// Validated answer batch and its provenance.
#[derive(Clone, Debug, PartialEq)]
pub struct Decision {
    /// Actual response model version used by calibration.
    pub model_version: String,
    /// Requested configured model slug.
    pub requested_model: String,
    /// Serving provider, when present.
    pub provider: Option<String>,
    /// Validated typed answers.
    pub answers: BTreeMap<String, Answer>,
    /// Original API usage, also retained on cache hits.
    pub usage: Usage,
    /// Network elapsed time; zero for cache hits.
    pub latency_ms: u64,
    /// Whether this result came from the in-memory cache.
    pub cached: bool,
}
/// Reasons the caller must use code-only behavior.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CodeOnlyReason {
    /// No API key was provided.
    NoKey,
    /// Daily budget is exhausted.
    OverDaily,
    /// Session budget is exhausted.
    OverSession,
}
/// Reasons no model judgment is available.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoDecisionReason {
    /// Requests are disabled by configuration.
    Disabled,
    /// State exceeds the configured UTF-8 byte limit.
    StateTooLarge,
    /// Every available model failed, or no model is available.
    AllFailed,
    /// The API rejected a request another model cannot fix.
    RequestRejected,
    /// The model chain contains an unpinned alias.
    InvalidConfiguration,
}
/// Fail-open result; network and validation errors never escape as `Result`.
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    /// A validated model decision.
    Decision(Decision),
    /// No judgment; let the caller's existing behavior continue.
    NoDecision(NoDecisionReason),
    /// Use the caller's deterministic implementation.
    CodeOnly(CodeOnlyReason),
}

/// Request to extract structured facts using Cloudflare Clairic.
#[derive(Clone, Debug)]
pub struct ExtractRequest {
    /// Full local session identifier.
    pub session_id: String,
    /// Redacted, bounded UTF-8 session evidence.
    pub state: String,
    /// Typed extraction fields keyed by field name.
    pub fields: BTreeMap<String, ClairicFieldSpec>,
}

/// Extracted Clairic answers and usage provenance.
#[derive(Clone, Debug, PartialEq)]
pub struct ClairicResult {
    /// Actual response model version (`clairic-27b`).
    pub model_version: String,
    /// Requested configured model slug.
    pub requested_model: String,
    /// Extracted typed answers keyed by field name.
    pub answers: BTreeMap<String, ClairicAnswer>,
    /// Whether any generated answer or list was invalid or incomplete.
    pub truncated: bool,
    /// Token usage and computed USD cost.
    pub usage: Usage,
    /// Network elapsed time in milliseconds.
    pub latency_ms: u64,
}

/// Fail-open result of a Clairic extraction call.
#[derive(Clone, Debug, PartialEq)]
pub enum ClairicOutcome {
    /// Validated extracted answers.
    Extracted(ClairicResult),
    /// No extraction; caller falls back to deterministic facts only.
    NoDecision(NoDecisionReason),
    /// Caller must use deterministic facts only (no key or budget exhausted).
    CodeOnly(CodeOnlyReason),
}
/// Decisions client with injected transport, clock, and spend ledger.
#[allow(clippy::module_name_repetitions)] // Public names follow the decision-client contract.
pub struct DecisionClient<T: Transport, C: Clock, L: SpendLedger> {
    config: DecideConfig,
    key: Option<ApiKey>,
    transport: T,
    clock: Arc<C>,
    ledger: L,
    chain: ModelChain<Arc<C>>,
    cache: DecisionCache<Arc<C>>,
    budget: Budget,
}
impl<T: Transport, C: Clock, L: SpendLedger> DecisionClient<T, C, L> {
    /// Create an isolated client with an empty cache and fresh health state.
    #[must_use]
    pub fn new(
        config: DecideConfig,
        key: Option<ApiKey>,
        transport: T,
        clock: C,
        ledger: L,
    ) -> Self {
        let clock = Arc::new(clock);
        let chain = ModelChain::new(&config.chain, clock.clone());
        let cache = DecisionCache::new(clock.clone());
        let budget = Budget::new(config.daily_cap_usd, config.session_cap_usd);
        Self {
            config,
            key,
            transport,
            clock,
            ledger,
            chain,
            cache,
            budget,
        }
    }
    /// Ask one model at a time until a valid answer is available.
    ///
    /// # Panics
    /// Requires a Tokio runtime with its time driver enabled.
    #[allow(clippy::needless_pass_by_value)] // The async operation owns its request until completion.
    pub async fn decide(&self, req: DecideRequest) -> Outcome {
        if let Some(outcome) = self.gate(&req) {
            return outcome;
        }
        match self.config.backend {
            DecideProvider::Cloudflare => self.decide_cloudflare(&req).await,
            DecideProvider::OpenRouter => self.decide_openrouter(&req).await,
        }
    }
    async fn decide_cloudflare(&self, req: &DecideRequest) -> Outcome {
        let flash = &self.config.cloudflare.flash_model;
        let full = &self.config.cloudflare.model;
        if let Some(cached) = self.cached(full, req) {
            return cached;
        }
        if let Some(cached) = self.cached(flash, req) {
            if let Outcome::Decision(ref decision) = cached
                && full != flash
                && decision_confidence(&decision.answers)
                    .is_some_and(|c| c < self.config.cloudflare.escalate_below)
            {
                return self.attempt(full, req).await;
            }
            return cached;
        }
        let outcome = self.attempt(flash, req).await;
        match &outcome {
            Outcome::Decision(decision)
                if full != flash
                    && decision_confidence(&decision.answers)
                        .is_some_and(|c| c < self.config.cloudflare.escalate_below) =>
            {
                self.attempt(full, req).await
            }
            Outcome::NoDecision(NoDecisionReason::AllFailed) if full != flash => {
                self.attempt(full, req).await
            }
            _ => outcome,
        }
    }
    async fn decide_openrouter(&self, req: &DecideRequest) -> Outcome {
        let models = self.chain.active_models();
        for model in &models {
            if let Some(cached) = self.cached(model, req) {
                return cached;
            }
        }
        for model in &models {
            let outcome = self.attempt(model, req).await;
            if !matches!(outcome, Outcome::NoDecision(NoDecisionReason::AllFailed)) {
                return outcome;
            }
        }
        Outcome::NoDecision(NoDecisionReason::AllFailed)
    }
    /// Ask the primary and Jev reference concurrently, returning independent outcomes.
    /// A custom chain without Jev uses its first two slots. A configured but unavailable
    /// Jev reference fails open instead of substituting a different model silently.
    /// Each model is attempted once; combining their answers belongs to calibration.
    ///
    /// # Panics
    /// Requires a Tokio runtime with its time driver enabled.
    #[allow(clippy::needless_pass_by_value)] // The async operation owns its request until completion.
    pub async fn decide_agreement(&self, req: DecideRequest) -> (Outcome, Outcome) {
        if let Some(outcome) = self.gate(&req) {
            return (outcome.clone(), outcome);
        }
        let models = self.chain.active_models();
        let reference_configured = self
            .config
            .chain
            .iter()
            .any(|m| m.slug.starts_with("typesafe/jev-"));
        let primary = models
            .iter()
            .find(|m| !reference_configured || !m.starts_with("typesafe/jev-"));
        let reference = if reference_configured {
            models.iter().find(|m| m.starts_with("typesafe/jev-"))
        } else {
            models.get(1)
        };
        tokio::join!(
            self.agreement_slot(primary.map(String::as_str), &req),
            self.agreement_slot(reference.map(String::as_str), &req)
        )
    }
    /// Probe each free slot explicitly and activate only successful slots.
    /// Probes bypass the cache but obey the ordinary key, size, budget, and timeout checks.
    ///
    /// # Panics
    /// Requires a Tokio runtime with its time driver enabled.
    #[allow(clippy::needless_pass_by_value)] // The async operation owns its request until completion.
    pub async fn reprobe_free(&self, req: DecideRequest) -> Vec<Outcome> {
        if let Some(outcome) = self.gate(&req) {
            return vec![outcome];
        }
        let mut outcomes = Vec::new();
        for model in self.chain.free_models() {
            let outcome = self.attempt(&model, &req).await;
            match &outcome {
                Outcome::Decision(_) => self.chain.reprobe_free(&model, true),
                Outcome::NoDecision(NoDecisionReason::AllFailed) => {
                    self.chain.reprobe_free(&model, false);
                }
                _ => {}
            }
            let stop = matches!(
                outcome,
                Outcome::CodeOnly(_) | Outcome::NoDecision(NoDecisionReason::RequestRejected)
            );
            outcomes.push(outcome);
            if stop {
                break;
            }
        }
        outcomes
    }
    /// Available model slugs in the current effective order.
    #[must_use]
    pub fn active_models(&self) -> Vec<String> {
        match self.config.backend {
            DecideProvider::Cloudflare => vec![
                self.config.cloudflare.flash_model.clone(),
                self.config.cloudflare.model.clone(),
            ],
            DecideProvider::OpenRouter => self.chain.active_models(),
        }
    }

    /// Configured free slots, including ones that have not answered yet.
    #[must_use]
    pub fn free_models(&self) -> Vec<String> {
        self.chain.free_models()
    }

    /// Restore a durable availability result; ignores models outside configured free slots.
    pub fn restore_free_model(&self, model: &str, succeeded: bool) {
        self.chain.reprobe_free(model, succeeded);
    }

    /// Probe configured free slots using the same request as doctor and the live client's
    /// ordinary privacy, deadline, and budget gates. Success updates this client's live chain.
    pub async fn probe_free_models(&self, session_id: &str) -> Vec<crate::probe::FreeProbeResult> {
        let models = self.free_models();
        let outcomes = self
            .reprobe_free(crate::probe::availability_request(session_id))
            .await;
        models
            .into_iter()
            .zip(outcomes)
            .map(|(model, outcome)| crate::probe::FreeProbeResult { model, outcome })
            .collect()
    }

    /// Extract structured repository facts from redacted session evidence using Clairic.
    ///
    /// Obeys the same `enabled`, key, `max_state_bytes`, daily/session budget caps, timeout,
    /// and spend ledger accounting as [`Self::decide`].
    #[allow(clippy::needless_pass_by_value)] // The async operation owns its request until completion.
    pub async fn extract_clairic(&self, req: ExtractRequest) -> ClairicOutcome {
        if self.config.backend != DecideProvider::Cloudflare {
            return ClairicOutcome::NoDecision(NoDecisionReason::Disabled);
        }
        if let Some(outcome) = self.gate_fields(&req.session_id, &req.state) {
            return match outcome {
                Outcome::NoDecision(r) => ClairicOutcome::NoDecision(r),
                Outcome::CodeOnly(r) => ClairicOutcome::CodeOnly(r),
                Outcome::Decision(_) => ClairicOutcome::NoDecision(NoDecisionReason::AllFailed),
            };
        }
        if req.state.trim().is_empty() || req.fields.is_empty() {
            return ClairicOutcome::NoDecision(NoDecisionReason::RequestRejected);
        }
        let Some(key) = self.key.as_ref() else {
            return ClairicOutcome::CodeOnly(CodeOnlyReason::NoKey);
        };
        let model = &self.config.cloudflare.clairic_model;
        let payload = ClairicRequest {
            model: cloudflare_model_selector(model).into(),
            state: req.state,
            fields: req.fields,
        };
        let started = tokio::time::Instant::now();
        let reply = match serde_json::to_string(&payload) {
            Ok(body) => self.send_body(model, key, body).await,
            Err(_) => Err(Failure::Serialization),
        };
        let latency_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        let field_names: Vec<String> = payload.fields.keys().cloned().collect();
        let record_clairic = |model_version: Option<String>,
                              input_tokens: u64,
                              output_tokens: u64,
                              cost_usd: Option<f64>,
                              outcome: &str| {
            self.ledger.record(DecisionRow {
                ts_ms: self.clock.now_ms(),
                session_id: req.session_id.clone(),
                purpose: Purpose::FactExtraction,
                requested_model: model.clone(),
                model_version,
                provider: Some("cloudflare".into()),
                input_tokens,
                output_tokens,
                cost_usd,
                latency_ms,
                question_names: field_names.clone(),
                outcome: outcome.into(),
                cached: false,
            });
        };
        let reply = match reply {
            Ok(reply) => reply,
            Err(failure) => {
                record_clairic(None, 0, 0, None, &failure.reason());
                return ClairicOutcome::NoDecision(NoDecisionReason::AllFailed);
            }
        };
        if !(200..300).contains(&reply.status) {
            record_clairic(None, 0, 0, None, &Failure::Http(reply.status).reason());
            return ClairicOutcome::NoDecision(if is_non_retryable(reply.status) {
                NoDecisionReason::RequestRejected
            } else {
                NoDecisionReason::AllFailed
            });
        }
        let response = match parse_clairic_response(&reply.body, model) {
            Ok(response) => response,
            Err(CloudflareParseError::EnvelopeHttp(status)) => {
                record_clairic(None, 0, 0, None, &Failure::Http(status).reason());
                return ClairicOutcome::NoDecision(if is_non_retryable(status) {
                    NoDecisionReason::RequestRejected
                } else {
                    NoDecisionReason::AllFailed
                });
            }
            Err(CloudflareParseError::Unparsable) => {
                record_clairic(None, 0, 0, None, &Failure::Unparsable.reason());
                return ClairicOutcome::NoDecision(NoDecisionReason::AllFailed);
            }
        };
        record_clairic(
            Some(response.model.clone()),
            response.usage.input_tokens,
            response.usage.output_tokens,
            response.usage.cost,
            "ok",
        );
        ClairicOutcome::Extracted(ClairicResult {
            model_version: response.model,
            requested_model: model.clone(),
            answers: response.answers,
            truncated: response.truncated,
            usage: response.usage,
            latency_ms,
        })
    }

    fn gate(&self, req: &DecideRequest) -> Option<Outcome> {
        self.gate_fields(&req.session_id, &req.state)
    }
    fn gate_fields(&self, session_id: &str, state: &str) -> Option<Outcome> {
        if !self.config.enabled {
            return Some(Outcome::NoDecision(NoDecisionReason::Disabled));
        }
        if self.key.is_none() {
            return Some(Outcome::CodeOnly(CodeOnlyReason::NoKey));
        }
        if let Some(outcome) = self.budget_check(session_id) {
            return Some(outcome);
        }
        if state.len() > self.config.max_state_bytes {
            return Some(Outcome::NoDecision(NoDecisionReason::StateTooLarge));
        }
        if self.config.validate().is_err() {
            return Some(Outcome::NoDecision(NoDecisionReason::InvalidConfiguration));
        }
        None
    }
    fn budget_gate(&self, req: &DecideRequest) -> Option<Outcome> {
        self.budget_check(&req.session_id)
    }
    fn budget_check(&self, session_id: &str) -> Option<Outcome> {
        match self
            .budget
            .check(&self.ledger, self.clock.now_ms(), session_id)
        {
            BudgetVerdict::Allowed => None,
            BudgetVerdict::OverDaily => Some(Outcome::CodeOnly(CodeOnlyReason::OverDaily)),
            BudgetVerdict::OverSession => Some(Outcome::CodeOnly(CodeOnlyReason::OverSession)),
        }
    }
    fn cached(&self, model: &str, req: &DecideRequest) -> Option<Outcome> {
        let response = self
            .cache
            .get(model, &req.state, &req.questions, req.purpose)?;
        self.record(req, model, Some(&response), 0, "ok", true);
        Some(decision(model, response, 0, true))
    }
    async fn agreement_slot(&self, model: Option<&str>, req: &DecideRequest) -> Outcome {
        let Some(model) = model else {
            return Outcome::NoDecision(NoDecisionReason::AllFailed);
        };
        if let Some(cached) = self.cached(model, req) {
            return cached;
        }
        self.attempt(model, req).await
    }
    async fn send(
        &self,
        model: &str,
        req: &DecideRequest,
        key: &ApiKey,
    ) -> Result<HttpReply, Failure> {
        let body = match self.config.backend {
            DecideProvider::Cloudflare => {
                let request = CloudflareRequest {
                    model: cloudflare_model_selector(model).into(),
                    state: serde_json::Value::String(req.state.clone()),
                    questions: req.questions.clone(),
                };
                serde_json::to_string(&request).map_err(|_| Failure::Serialization)?
            }
            DecideProvider::OpenRouter => {
                let request = DecisionsRequest {
                    model: model.into(),
                    state: serde_json::Value::String(req.state.clone()),
                    questions: req.questions.clone(),
                    provider: Some(self.config.provider.clone()),
                    session_id: Some(req.session_id.clone()),
                    user: None,
                };
                serde_json::to_string(&request).map_err(|_| Failure::Serialization)?
            }
        };
        self.send_body(model, key, body).await
    }
    async fn send_body(
        &self,
        model: &str,
        key: &ApiKey,
        body: String,
    ) -> Result<HttpReply, Failure> {
        match tokio::time::timeout(
            Duration::from_millis(self.config.timeout_ms),
            self.transport.post_model_decision(key, model, body),
        )
        .await
        {
            Ok(Ok(reply)) => Ok(reply),
            Ok(Err(_)) => Err(Failure::Transport),
            Err(_) => Err(Failure::Timeout),
        }
    }
    async fn attempt(&self, model: &str, req: &DecideRequest) -> Outcome {
        // A failed request may still have accrued spend; check again before each retry.
        if let Some(outcome) = self.budget_gate(req) {
            return outcome;
        }
        let Some(key) = self.key.as_ref() else {
            return Outcome::CodeOnly(CodeOnlyReason::NoKey);
        };
        let started = tokio::time::Instant::now();
        let reply = self.send(model, req, key).await;
        let latency_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        let reply = match reply {
            Ok(reply) => reply,
            Err(failure) => return self.failed(model, req, None, latency_ms, failure),
        };
        if !(200..300).contains(&reply.status) {
            return self.failed(model, req, None, latency_ms, Failure::Http(reply.status));
        }
        let response = match self.config.backend {
            DecideProvider::Cloudflare => match parse_cloudflare_response(&reply.body, model) {
                Ok(response) => response,
                Err(CloudflareParseError::EnvelopeHttp(status)) => {
                    return self.failed(model, req, None, latency_ms, Failure::Http(status));
                }
                Err(CloudflareParseError::Unparsable) => {
                    return self.failed(model, req, None, latency_ms, Failure::Unparsable);
                }
            },
            DecideProvider::OpenRouter => {
                let Ok(response) = serde_json::from_str::<DecisionsResponse>(&reply.body) else {
                    return self.failed(model, req, None, latency_ms, Failure::Unparsable);
                };
                response
            }
        };
        if api::validate(&req.questions, &response).is_err() {
            return self.failed(
                model,
                req,
                Some(&response),
                latency_ms,
                Failure::InvalidAnswer,
            );
        }
        self.chain.record_success(model);
        self.record(req, model, Some(&response), latency_ms, "ok", false);
        self.cache.insert(
            model,
            &req.state,
            &req.questions,
            req.purpose,
            response.clone(),
        );
        decision(model, response, latency_ms, false)
    }
    fn failed(
        &self,
        model: &str,
        req: &DecideRequest,
        response: Option<&DecisionsResponse>,
        latency_ms: u64,
        failure: Failure,
    ) -> Outcome {
        let reason = failure.reason();
        self.record(req, model, response, latency_ms, &reason, false);
        tracing::warn!(
            model,
            purpose = req.purpose.as_str(),
            reason,
            "decision attempt failed"
        );
        if matches!(failure, Failure::Http(status) if is_non_retryable(status)) {
            Outcome::NoDecision(NoDecisionReason::RequestRejected)
        } else {
            self.chain.record_failure(model);
            Outcome::NoDecision(NoDecisionReason::AllFailed)
        }
    }
    fn record(
        &self,
        req: &DecideRequest,
        model: &str,
        response: Option<&DecisionsResponse>,
        latency_ms: u64,
        outcome: &str,
        cached: bool,
    ) {
        self.ledger.record(DecisionRow {
            ts_ms: self.clock.now_ms(),
            session_id: req.session_id.clone(),
            purpose: req.purpose,
            requested_model: model.into(),
            model_version: response.map(|r| r.model.clone()),
            provider: response.and_then(|r| r.provider.clone()),
            input_tokens: response.map_or(0, |r| r.usage.input_tokens),
            output_tokens: response.map_or(0, |r| r.usage.output_tokens),
            cost_usd: if cached {
                Some(0.0)
            } else {
                response.and_then(|r| r.usage.cost)
            },
            latency_ms,
            question_names: req.questions.keys().cloned().collect(),
            outcome: outcome.into(),
            cached,
        });
    }
}
#[derive(Clone, Copy)]
enum Failure {
    Serialization,
    Transport,
    Timeout,
    Http(u16),
    Unparsable,
    InvalidAnswer,
}
impl Failure {
    fn reason(self) -> String {
        match self {
            Self::Serialization => "serialization".into(),
            Self::Transport => "transport".into(),
            Self::Timeout => "timeout".into(),
            Self::Http(status) => format!("http_{status}"),
            Self::Unparsable => "unparsable_body".into(),
            Self::InvalidAnswer => "invalid_answer".into(),
        }
    }
}
fn decision(model: &str, response: DecisionsResponse, latency_ms: u64, cached: bool) -> Outcome {
    Outcome::Decision(Decision {
        model_version: response.model,
        requested_model: model.into(),
        provider: response.provider,
        answers: response.answers,
        usage: response.usage,
        latency_ms,
        cached,
    })
}
