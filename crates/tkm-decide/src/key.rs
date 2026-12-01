//! Explicit API key loading with restrictive file permissions.
use std::{
    fmt,
    path::{Path, PathBuf},
};
/// API secret; intentionally has no `Display` implementation.
#[derive(Clone)]
#[allow(clippy::module_name_repetitions)] // Public names follow the decision-client contract.
pub struct ApiKey(String);
impl fmt::Debug for ApiKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ApiKey([REDACTED])")
    }
}
impl ApiKey {
    /// Expose the secret exclusively for constructing the authorization header.
    #[must_use]
    pub fn expose_secret(&self) -> &str {
        &self.0
    }
}
/// Key loading failure; messages never contain secret values.
#[derive(Debug, thiserror::Error)]
#[allow(clippy::module_name_repetitions)] // Public names follow the decision-client contract.
pub enum KeyError {
    /// No nonempty key assignment was found.
    #[error("no OPENROUTER_API_KEY found")]
    Missing,
    /// File permissions allow access by the group or other users.
    #[error("key file {0} must have no group or other permissions (use mode 0600)")]
    InsecurePermissions(
        /// Selected key file with overly broad permissions.
        PathBuf,
    ),
    /// Reading the selected key file failed.
    #[error("could not read key file: {0}")]
    Io(
        /// Underlying filesystem failure, excluding file contents.
        #[from]
        std::io::Error,
    ),
}
/// Cloudflare Workers AI credentials; `Debug` redacts the API token.
#[derive(Clone)]
pub struct CloudflareCredentials {
    /// Cloudflare account identifier.
    pub account_id: String,
    /// Cloudflare API token with Workers AI permissions.
    pub token: ApiKey,
}
impl fmt::Debug for CloudflareCredentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CloudflareCredentials")
            .field("account_id", &self.account_id)
            .field("token", &self.token)
            .finish()
    }
}
/// Default `OpenRouter` key file below the supplied home directory.
#[must_use]
pub fn default_key_file(home: &Path) -> PathBuf {
    home.join(".config/tokenimum/openrouter.env")
}
/// Default Cloudflare credentials file below the supplied home directory.
#[must_use]
pub fn default_cloudflare_key_file(home: &Path) -> PathBuf {
    home.join(".config/tokenimum/cloudflare.env")
}
/// Load `CLOUDFLARE_ACCOUNT_ID` and `CLOUDFLARE_API_TOKEN` from environment variables
/// first, falling back independently to a mode-0600 `cloudflare.env` file.
///
/// # Errors
/// Returns missing key, I/O, or insecure file permission errors.
pub fn load_cloudflare_credentials(
    account_id_env: Option<String>,
    token_env: Option<String>,
    key_file: &Path,
) -> Result<CloudflareCredentials, KeyError> {
    let clean = |v: Option<String>| v.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty());
    let (env_account, env_token) = (clean(account_id_env), clean(token_env));
    if let (Some(account_id), Some(token)) = (env_account.clone(), env_token.clone()) {
        return Ok(CloudflareCredentials {
            account_id,
            token: key_from_value(token)?,
        });
    }
    let text = read_secure_key_file(key_file)?;
    let file_account = env_account.or_else(|| find_dotenv_var(&text, "CLOUDFLARE_ACCOUNT_ID"));
    let file_token = env_token.or_else(|| find_dotenv_var(&text, "CLOUDFLARE_API_TOKEN"));
    match (file_account, file_token) {
        (Some(account_id), Some(token)) => Ok(CloudflareCredentials {
            account_id,
            token: key_from_value(token)?,
        }),
        _ => Err(KeyError::Missing),
    }
}
/// Load the environment value first, then the reuse file or default file in place.
///
/// # Errors
/// Returns missing key, I/O, or insecure file permission errors.
pub fn load_key(
    env: Option<String>,
    key_file: &Path,
    reuse_path: Option<&Path>,
) -> Result<ApiKey, KeyError> {
    if let Some(value) = env.filter(|value| !value.trim().is_empty()) {
        return key_from_value(value);
    }
    let path = reuse_path.unwrap_or(key_file);
    let text = read_secure_key_file(path)?;
    find_dotenv_var(&text, "OPENROUTER_API_KEY")
        .ok_or(KeyError::Missing)
        .and_then(key_from_value)
}
fn read_secure_key_file(path: &Path) -> Result<String, KeyError> {
    let mut file = std::fs::File::open(path).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            KeyError::Missing
        } else {
            KeyError::Io(error)
        }
    })?;
    // Inspect the opened file rather than re-statting its path before reading.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if file.metadata()?.permissions().mode() & 0o077 != 0 {
            return Err(KeyError::InsecurePermissions(path.to_path_buf()));
        }
    }
    let mut text = String::new();
    std::io::Read::read_to_string(&mut file, &mut text)?;
    Ok(text)
}
fn find_dotenv_var(text: &str, key_name: &str) -> Option<String> {
    // Dotenv assignments override earlier ones, ignoring empty or invalid values.
    for line in text.lines().rev() {
        let line = line.trim();
        let line = line.strip_prefix("export ").map_or(line, str::trim_start);
        let Some((name, value)) = line.split_once('=') else {
            continue;
        };
        if name.trim() != key_name {
            continue;
        }
        if let Ok(parsed) = parse_assignment(value) {
            let trimmed = parsed.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_owned());
            }
        }
    }
    None
}
fn key_from_value(value: String) -> Result<ApiKey, KeyError> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(KeyError::Missing);
    }
    if trimmed.len() == value.len() {
        Ok(ApiKey(value))
    } else {
        Ok(ApiKey(trimmed.to_owned()))
    }
}
fn parse_assignment(value: &str) -> Result<String, KeyError> {
    let value = value.trim_start();
    if let Some(quote) = value.chars().next().filter(|c| matches!(c, '\'' | '"')) {
        let rest = &value[quote.len_utf8()..];
        let Some(end) = rest.find(quote) else {
            return Err(KeyError::Missing);
        };
        let trailing = rest[end + quote.len_utf8()..].trim_start();
        if !trailing.is_empty() && !trailing.starts_with('#') {
            return Err(KeyError::Missing);
        }
        Ok(rest[..end].to_owned())
    } else {
        Ok(value
            .split('#')
            .next()
            .unwrap_or_default()
            .trim()
            .to_owned())
    }
}
