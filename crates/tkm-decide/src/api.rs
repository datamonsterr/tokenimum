//! Typed `OpenRouter` Decisions wire format and answer validation.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Provider routing and data collection preferences.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProviderPrefs {
    /// Whether providers may collect request data (`deny` by default).
    pub data_collection: String,
    /// Whether `OpenRouter` may try another provider.
    pub allow_fallbacks: bool,
}
impl Default for ProviderPrefs {
    fn default() -> Self {
        Self {
            data_collection: "deny".into(),
            allow_fallbacks: true,
        }
    }
}
/// Guidance for the two outcomes of a noul question.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoulCriteria {
    /// Guidance for a true answer.
    #[serde(rename = "true")]
    pub when_true: String,
    /// Guidance for a false answer.
    #[serde(rename = "false")]
    pub when_false: String,
}
/// One typed question in a purpose's batch.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Question {
    /// Probability that a condition holds.
    Noul {
        /// Complete judgment instructions.
        instructions: String,
        /// Optional guidance for each boolean outcome.
        #[serde(skip_serializing_if = "Option::is_none")]
        criteria: Option<NoulCriteria>,
    },
    /// Select one named option.
    Choice {
        /// Complete judgment instructions.
        instructions: String,
        /// Option names and their guidance.
        criteria: BTreeMap<String, String>,
    },
    /// Expected index among ordered levels.
    Score {
        /// Complete judgment instructions.
        instructions: String,
        /// Ordered guidance, from index zero upwards.
        criteria: Vec<String>,
    },
}
/// A single Decisions API request.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DecisionsRequest {
    /// Requested, pinned model slug.
    pub model: String,
    /// Already built and redacted state (string, object, or array).
    pub state: serde_json::Value,
    /// All questions for one purpose.
    pub questions: BTreeMap<String, Question>,
    /// Optional provider preferences.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider: Option<ProviderPrefs>,
    /// Session identifier, serialized as at most 256 Unicode characters.
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "serialize_session_id"
    )]
    pub session_id: Option<String>,
    /// Optional end-user identifier.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
}
#[allow(clippy::ref_option)] // serde serialize_with signature
fn serialize_session_id<S: serde::Serializer>(
    value: &Option<String>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    value
        .as_deref()
        .map(truncate_session_id)
        .serialize(serializer)
}
/// Truncate a session identifier at a Unicode character boundary.
#[must_use]
pub fn truncate_session_id(value: &str) -> String {
    value.chars().take(256).collect()
}
/// Usage returned by the Decisions API.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Usage {
    /// Input tokens billed by the provider.
    pub input_tokens: u64,
    /// Output tokens returned by the provider.
    pub output_tokens: u64,
    /// Actual request cost in USD, when supplied by the API.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cost: Option<f64>,
}
/// Typed answer; unsupported types deserialize as `Unknown`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Answer {
    /// Probability of the true outcome.
    Noul {
        /// Probability in the inclusive range zero to one.
        noul: f64,
    },
    /// Chosen option and optional probability metadata.
    Choice {
        /// Name of the chosen criteria key.
        choice: String,
        /// Confidence in the selected option.
        #[serde(skip_serializing_if = "Option::is_none")]
        confidence: Option<f64>,
        /// Probabilities by option name.
        #[serde(skip_serializing_if = "Option::is_none")]
        probabilities: Option<BTreeMap<String, f64>>,
    },
    /// Probability-weighted index among ordered criteria.
    Score {
        /// Expected index, from zero to the last criterion.
        score: f64,
        /// Confidence in the expected index.
        #[serde(skip_serializing_if = "Option::is_none")]
        confidence: Option<f64>,
        /// API-provided index descriptions, possibly structured.
        #[serde(skip_serializing_if = "Option::is_none")]
        legend: Option<BTreeMap<String, serde_json::Value>>,
        /// Probabilities by criterion index.
        #[serde(skip_serializing_if = "Option::is_none")]
        probabilities: Option<BTreeMap<String, f64>>,
    },
    /// An unsupported answer type, rejected by validation when asked.
    #[serde(other)]
    Unknown,
}
/// A Decisions API response.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DecisionsResponse {
    /// Optional API generation identifier.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// Actual model version that answered.
    pub model: String,
    /// Provider that served this request.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    /// Answers indexed by the question name.
    pub answers: BTreeMap<String, Answer>,
    /// Token counts and optional actual cost.
    pub usage: Usage,
}
/// An answer that cannot safely be consumed by the caller.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("invalid answer for {question}: {reason}")]
pub struct InvalidAnswer {
    /// Question whose answer failed validation.
    pub question: String,
    /// Safe, static reason, containing no request state.
    pub reason: &'static str,
}
/// Validate every requested answer against its question.
///
/// # Errors
/// Returns an error for missing, mismatched, or out-of-range answers.
pub fn validate(
    questions: &BTreeMap<String, Question>,
    response: &DecisionsResponse,
) -> Result<(), InvalidAnswer> {
    for (name, question) in questions {
        let invalid = |reason| InvalidAnswer {
            question: name.clone(),
            reason,
        };
        let answer = response
            .answers
            .get(name)
            .ok_or_else(|| invalid("missing answer"))?;
        match (question, answer) {
            (Question::Noul { .. }, Answer::Noul { .. }) => {}
            (Question::Choice { criteria, .. }, Answer::Choice { choice, .. }) => {
                if !criteria.contains_key(choice) {
                    return Err(invalid("choice is not a criteria key"));
                }
            }
            (Question::Score { criteria, .. }, Answer::Score { score, .. }) => {
                // Bound the conversion so it is exact, even on 64-bit platforms.
                let last = criteria
                    .len()
                    .checked_sub(1)
                    .and_then(|n| u32::try_from(n).ok());
                if !score.is_finite() || last.is_none_or(|n| !(0.0..=f64::from(n)).contains(score))
                {
                    return Err(invalid("score is outside the criteria range"));
                }
            }
            _ => return Err(invalid("answer type does not match question")),
        }
        if !probabilities_valid(answer) {
            return Err(invalid(
                "unsupported answer or probability outside zero to one",
            ));
        }
    }
    Ok(())
}
fn probability_valid(value: f64) -> bool {
    value.is_finite() && (0.0..=1.0).contains(&value)
}
fn probabilities_valid(answer: &Answer) -> bool {
    match answer {
        Answer::Noul { noul } => probability_valid(*noul),
        Answer::Choice {
            confidence,
            probabilities,
            ..
        }
        | Answer::Score {
            confidence,
            probabilities,
            ..
        } => {
            confidence.is_none_or(probability_valid)
                && probabilities
                    .as_ref()
                    .is_none_or(|values| values.values().copied().all(probability_valid))
        }
        Answer::Unknown => false,
    }
}

/// Cloudflare Workers AI Clef / Clef-flash request payload.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CloudflareRequest {
    /// Model selector (`clef` or `clef-flash`).
    pub model: String,
    /// Already built and redacted state (string, object, or array).
    pub state: serde_json::Value,
    /// All questions for one purpose.
    pub questions: BTreeMap<String, Question>,
}

/// Return the short selector (`clef`, `clef-flash`, `clairic`) expected in the JSON body.
#[must_use]
pub fn cloudflare_model_selector(model: &str) -> &str {
    let trimmed = model.trim();
    trimmed.strip_prefix("@cf/cloudflare/").unwrap_or(trimmed)
}

/// Return the full `@cf/...` Workers AI model ID used in the `/ai/run/{model}` URL.
#[must_use]
pub fn cloudflare_model_id(model: &str) -> String {
    let trimmed = model.trim();
    if trimmed.starts_with("@cf/") {
        trimmed.to_owned()
    } else {
        format!("@cf/cloudflare/{trimmed}")
    }
}

/// Failure when unwrapping or parsing a Cloudflare Workers AI response.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloudflareParseError {
    /// The Workers AI envelope reported `success: false` with a mapped HTTP status.
    EnvelopeHttp(u16),
    /// The body was not valid JSON or lacked the expected fields.
    Unparsable,
}

fn workers_ai_status(code: u64) -> u16 {
    match code {
        10000 => 401,
        3023 | 3041 | 5016 | 5018 | 5035 => 403,
        3003 | 3039 | 5004 | 5006 | 5007 => 400,
        3042 => 404,
        3007 | 3008 => 408,
        3036 | 3040 => 429,
        400..=599 => u16::try_from(code).unwrap_or(502),
        _ => 502,
    }
}

fn unwrap_cloudflare_envelope(body: &str) -> Result<serde_json::Value, CloudflareParseError> {
    let mut data: serde_json::Value =
        serde_json::from_str(body).map_err(|_| CloudflareParseError::Unparsable)?;
    match data.get("success").and_then(serde_json::Value::as_bool) {
        Some(true) => data
            .get_mut("result")
            .filter(|v| v.is_object())
            .map(serde_json::Value::take)
            .ok_or(CloudflareParseError::Unparsable),
        Some(false) => {
            let status = data
                .get("errors")
                .and_then(serde_json::Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|err| err.get("code").and_then(serde_json::Value::as_u64))
                .map(workers_ai_status)
                .min_by_key(|&s| !matches!(s, 401 | 403 | 400))
                .unwrap_or(502);
            Err(CloudflareParseError::EnvelopeHttp(status))
        }
        None if data.get("result").is_none()
            && data
                .get("answers")
                .is_some_and(serde_json::Value::is_object) =>
        {
            Ok(data)
        }
        None => Err(CloudflareParseError::Unparsable),
    }
}

/// Unwrap a Workers AI REST API envelope (or unwrapped compatible response) into a
/// [`DecisionsResponse`], filling `provider` and computed `usage.cost` when absent.
///
/// # Errors
/// Returns [`CloudflareParseError::EnvelopeHttp`] when `success` is `false` or
/// [`CloudflareParseError::Unparsable`] when the payload cannot be decoded.
pub fn parse_cloudflare_response(
    body: &str,
    requested_model: &str,
) -> Result<DecisionsResponse, CloudflareParseError> {
    let inner = unwrap_cloudflare_envelope(body)?;
    let mut response: DecisionsResponse =
        serde_json::from_value(inner).map_err(|_| CloudflareParseError::Unparsable)?;
    if response.provider.is_none() {
        response.provider = Some("cloudflare".into());
    }
    if response.usage.cost.is_none() {
        response.usage.cost =
            crate::pricing::cloudflare_cost_usd(requested_model, response.usage.input_tokens);
    }
    Ok(response)
}

/// Typed field specification for a Cloudflare Clairic extraction request.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ClairicFieldSpec {
    /// Clairic field type (`text`, `number`, `boolean`, `enum`, `object`, `list`, etc.).
    #[serde(rename = "type")]
    pub field_type: String,
    /// Optional extraction instructions.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub instructions: Option<String>,
    /// Whether `null` is allowed (defaults to `true` on the API).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nullable: Option<bool>,
    /// Item specification for `list` fields (`"text"`, `"number"`, `"date"`, or object spec).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub items: Option<serde_json::Value>,
    /// Maximum number of items for `list` fields.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_items: Option<u32>,
    /// Property specifications for `object` fields.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub properties: Option<BTreeMap<String, serde_json::Value>>,
    /// Allowed values for `enum` (or constrained `text`/`number`/`list`) fields.
    #[serde(rename = "enum", skip_serializing_if = "Option::is_none")]
    pub enum_values: Option<Vec<String>>,
    /// Regular expression constraint for `text` fields.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pattern: Option<String>,
}

/// Cloudflare Workers AI Clairic extraction request payload.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ClairicRequest {
    /// Model selector (`"clairic"` or `"@cf/cloudflare/clairic"`).
    pub model: String,
    /// Non-empty, redacted text evidence.
    pub state: String,
    /// Typed extraction fields keyed by field name.
    pub fields: BTreeMap<String, ClairicFieldSpec>,
}

/// One extracted field answer from a Clairic response.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ClairicAnswer {
    /// Field type echoed by Clairic.
    #[serde(rename = "type")]
    pub field_type: String,
    /// Extracted JSON value, or `null` when undetermined or invalid.
    pub value: serde_json::Value,
    /// Whether the generated value satisfied the field schema.
    #[serde(default)]
    pub valid: Option<bool>,
    /// Whether generation terminated normally.
    #[serde(default)]
    pub complete: Option<bool>,
    /// Probability that the field is null in the input.
    #[serde(default)]
    pub p_null: Option<f64>,
    /// Model confidence in the returned value.
    #[serde(default)]
    pub confidence: Option<f64>,
}

/// Unwrapped Cloudflare Workers AI Clairic response.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ClairicResponse {
    /// Actual model identifier (always `"clairic-27b"`).
    pub model: String,
    /// Extracted answers keyed by field name.
    pub answers: BTreeMap<String, ClairicAnswer>,
    /// Whether any generated answer or list was invalid or incomplete.
    #[serde(default)]
    pub truncated: bool,
    /// Token usage metadata.
    pub usage: Usage,
}

/// Unwrap a Workers AI REST API envelope into a [`ClairicResponse`], filling `usage.cost`.
///
/// # Errors
/// Returns [`CloudflareParseError::EnvelopeHttp`] when `success` is `false` or
/// [`CloudflareParseError::Unparsable`] when the payload cannot be decoded.
pub fn parse_clairic_response(
    body: &str,
    requested_model: &str,
) -> Result<ClairicResponse, CloudflareParseError> {
    let inner = unwrap_cloudflare_envelope(body)?;
    let mut response: ClairicResponse =
        serde_json::from_value(inner).map_err(|_| CloudflareParseError::Unparsable)?;
    if response.usage.cost.is_none() {
        response.usage.cost =
            crate::pricing::cloudflare_cost_usd(requested_model, response.usage.input_tokens);
    }
    Ok(response)
}

/// Confidence of the action-driving answer(s) in `[0.0, 1.0]`.
/// When a `LoopGuard` batch contains `"stuck"` alongside diagnostic questions (`"progress"`,
/// `"redirect"`), only `"stuck"` drives the action; otherwise the minimum across all answers
/// in the batch is returned. For `noul`, confidence is `|2 * p - 1|`.
#[must_use]
pub fn decision_confidence(answers: &BTreeMap<String, Answer>) -> Option<f64> {
    let answer_conf = |answer: &Answer| -> Option<f64> {
        match answer {
            Answer::Noul { noul } if noul.is_finite() => {
                Some((2.0 * (noul - 0.5).abs()).clamp(0.0, 1.0))
            }
            Answer::Choice {
                confidence,
                probabilities,
                ..
            } => confidence.or_else(|| {
                probabilities.as_ref().and_then(|p| {
                    p.values()
                        .copied()
                        .filter(|v| v.is_finite())
                        .reduce(f64::max)
                })
            }),
            Answer::Score { confidence, .. } => *confidence,
            _ => None,
        }
        .filter(|v| v.is_finite())
    };
    if let Some(stuck) = answers.get("stuck") {
        return answer_conf(stuck);
    }
    let mut min_conf: Option<f64> = None;
    for answer in answers.values() {
        if let Some(c) = answer_conf(answer) {
            min_conf = Some(min_conf.map_or(c, |m| m.min(c)));
        }
    }
    min_conf
}
