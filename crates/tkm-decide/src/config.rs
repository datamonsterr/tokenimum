//! Plain, serializable decision configuration; E4 supplies configuration I/O.
use crate::api::ProviderPrefs;
use serde::{Deserialize, Serialize};
/// Decision API backend provider.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DecideProvider {
    /// Cloudflare Workers AI System One models (default).
    #[default]
    Cloudflare,
    /// `OpenRouter` Decisions API.
    OpenRouter,
}
impl DecideProvider {
    /// Lowercase configuration name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Cloudflare => "cloudflare",
            Self::OpenRouter => "openrouter",
        }
    }
}
/// Cloudflare Workers AI System One configuration.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CloudflareConfig {
    /// Primary fast decision model id.
    pub flash_model: String,
    /// Escalation decision model id.
    pub model: String,
    /// Configured Clairic extraction model id.
    pub clairic_model: String,
    /// Escalate from `flash_model` to `model` when confidence is below this gate.
    pub escalate_below: f64,
    /// Path to `cloudflare.env` credentials file.
    pub key_file: String,
}
impl Default for CloudflareConfig {
    fn default() -> Self {
        Self {
            flash_model: "@cf/cloudflare/clef-flash".into(),
            model: "@cf/cloudflare/clef".into(),
            clairic_model: "@cf/cloudflare/clairic".into(),
            escalate_below: 0.70,
            key_file: "~/.config/tokenimum/cloudflare.env".into(),
        }
    }
}
/// One configured model chain slot.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChainModel {
    /// Pinned dated model slug, or a free probe slot.
    pub slug: String,
    /// Require a successful explicit probe before using this slot.
    #[serde(default)]
    pub free_probe: bool,
}
/// Decisions configuration with SPEC section 8 defaults.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
#[allow(clippy::module_name_repetitions)] // Public names follow the decision-client contract.
pub struct DecideConfig {
    /// Whether requests are enabled.
    pub enabled: bool,
    /// Active decision API provider (`cloudflare` or `openrouter`).
    pub backend: DecideProvider,
    /// Cloudflare Workers AI configuration.
    pub cloudflare: CloudflareConfig,
    /// Ordered `OpenRouter` model slots.
    pub chain: Vec<ChainModel>,
    /// Per-attempt network deadline in milliseconds.
    pub timeout_ms: u64,
    /// Maximum spend per UTC day, in USD.
    pub daily_cap_usd: f64,
    /// Maximum spend per session, in USD.
    pub session_cap_usd: f64,
    /// Maximum UTF-8 state length in bytes.
    pub max_state_bytes: usize,
    /// Whether the consumer requests agreement judgments.
    pub agreement: bool,
    /// `OpenRouter` provider privacy and fallback preferences.
    pub provider: ProviderPrefs,
}
impl Default for DecideConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            backend: DecideProvider::Cloudflare,
            cloudflare: CloudflareConfig::default(),
            chain: [
                ("perplexity/pplx-decider-flash-v1.3:free", true),
                ("perplexity/pplx-decider-flash-v1.2-20261016", false),
                ("typesafe/jev-1.14-20261014", false),
            ]
            .into_iter()
            .map(|(slug, free_probe)| ChainModel {
                slug: slug.into(),
                free_probe,
            })
            .collect(),
            timeout_ms: 1_500,
            daily_cap_usd: 0.50,
            session_cap_usd: 0.02,
            max_state_bytes: 16_384,
            agreement: false,
            provider: ProviderPrefs::default(),
        }
    }
}
/// Configuration rejected before requests can be sent.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("invalid decision configuration: {0}")]
#[allow(clippy::module_name_repetitions)] // Public names follow the decision-client contract.
pub struct ConfigError(
    /// Model slug or setting that violates validation requirements.
    pub String,
);
impl DecideConfig {
    /// Ensure model identifiers and thresholds are valid for the active provider.
    ///
    /// # Errors
    /// Returns the first invalid model slug or threshold setting.
    pub fn validate(&self) -> Result<(), ConfigError> {
        match self.backend {
            DecideProvider::Cloudflare => {
                for model in [
                    &self.cloudflare.flash_model,
                    &self.cloudflare.model,
                    &self.cloudflare.clairic_model,
                ] {
                    let trimmed = model.trim();
                    if trimmed.is_empty()
                        || trimmed.starts_with('~')
                        || trimmed.ends_with("-latest")
                    {
                        return Err(ConfigError(model.clone()));
                    }
                }
                if !self.cloudflare.escalate_below.is_finite()
                    || !(0.0..=1.0).contains(&self.cloudflare.escalate_below)
                {
                    return Err(ConfigError(format!(
                        "escalate_below={}",
                        self.cloudflare.escalate_below
                    )));
                }
            }
            DecideProvider::OpenRouter => {
                for model in &self.chain {
                    let slug = &model.slug;
                    let dated = slug.rsplit_once('-').is_some_and(|(_, date)| {
                        date.len() == 8 && date.bytes().all(|byte| byte.is_ascii_digit())
                    });
                    let latest = slug
                        .split(':')
                        .next()
                        .is_some_and(|base| base.ends_with("-latest"));
                    if slug.starts_with('~') || latest || !(dated || slug.ends_with(":free")) {
                        return Err(ConfigError(slug.clone()));
                    }
                }
            }
        }
        Ok(())
    }
}
