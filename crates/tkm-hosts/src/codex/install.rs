//! Codex hook registration in `hooks.json` (ADR 0011); `config.toml` is never touched.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tkm_proto::EventKind;
use toml_edit::{DocumentMut, value as toml_value};

use crate::writer::{self, HookSpec};
use crate::{AdapterError, InstallContext, InstallReport};

const AUTO_COMPACT_KEY: &str = "model_auto_compact_token_limit";

/// Reversible state for `model_auto_compact_token_limit` in `<codex_home>/config.toml`.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default)]
pub struct AutoCompactRecord {
    /// Path to `config.toml`.
    pub path: PathBuf,
    /// Whether `config.toml` existed before tokenimum wrote the key.
    pub file_existed: bool,
    /// Previous integer value of `model_auto_compact_token_limit`, if any.
    pub previous_limit: Option<i64>,
    /// Value last written by tokenimum.
    pub applied_limit: u64,
}

const HOST: &str = "codex";
/// Approximate tokens Codex accepts as hook context (its documented default).
const CONTEXT_LIMIT: u64 = 2_500;
const EVENTS: [(&str, EventKind); 5] = [
    ("SessionStart", EventKind::SessionStart),
    ("UserPromptSubmit", EventKind::Prompt),
    ("PostToolUse", EventKind::ToolDone),
    ("Stop", EventKind::TurnEnd),
    ("SessionEnd", EventKind::SessionEnd),
];

/// Writer root and `hooks.json` path for the requested scope.
fn paths(context: &InstallContext) -> (PathBuf, PathBuf) {
    match &context.repo_root {
        Some(repo) => (repo.clone(), repo.join(".codex/hooks.json")),
        None => (
            context.agent_home.clone(),
            context.agent_home.join("hooks.json"),
        ),
    }
}

fn handler(kind: EventKind) -> Value {
    let timeout = if kind == EventKind::Prompt { 3 } else { 1 };
    let mut handler = json!({
        "type": "command",
        "command": format!("tkm-hook --host {HOST} --event {}", kind.as_str()),
        "timeout": timeout,
    });
    // Codex warns when the limit is set on an event that cannot produce context.
    if matches!(
        kind,
        EventKind::SessionStart | EventKind::Prompt | EventKind::ToolDone
    ) {
        handler["additionalContextLimit"] = json!(CONTEXT_LIMIT);
    }
    handler
}

fn specs() -> Vec<HookSpec> {
    EVENTS
        .into_iter()
        .map(|(native, kind)| HookSpec {
            native_event: native.to_owned(),
            kind,
            matcher: (kind == EventKind::ToolDone).then(|| "*".to_owned()),
            handler: handler(kind),
        })
        .collect()
}

/// Codex skips hooks until the person trusts them; tokenimum never writes trust state.
fn trust_instructions(path: &Path) -> Vec<String> {
    vec![format!(
        "Run `codex`, open `/hooks`, then review and trust the tokenimum entries in {}.",
        path.display()
    )]
}

pub(super) fn install(context: &InstallContext) -> Result<InstallReport, AdapterError> {
    let (root, path) = paths(context);
    let mut report = writer::install_hooks(&root, &path, HOST, &specs(), context.dry_run)?;
    report.instructions = trust_instructions(&path);
    Ok(report)
}

pub(super) fn uninstall(context: &InstallContext) -> Result<InstallReport, AdapterError> {
    let (root, path) = paths(context);
    writer::uninstall_hooks(&root, &path, HOST, context.dry_run)
}

/// Sets `model_auto_compact_token_limit` in `<agent_home>/config.toml`, preserving comments and
/// foreign entries, and returns the updated reversible record.
///
/// # Errors
/// Returns [`AdapterError`] if the target escapes `agent_home` or `config.toml` is invalid TOML.
pub fn apply_auto_compact_limit(
    agent_home: &Path,
    limit: u64,
    existing: Option<&AutoCompactRecord>,
    dry_run: bool,
) -> Result<AutoCompactRecord, AdapterError> {
    let config_path = agent_home.join("config.toml");
    let target = writer::safe_target(agent_home, &config_path)?;
    let original = writer::read_optional(&target)?;
    let file_existed = existing.map_or(original.is_some(), |rec| rec.file_existed);
    let mut doc: DocumentMut =
        original
            .as_deref()
            .unwrap_or("")
            .parse()
            .map_err(|e: toml_edit::TomlError| AdapterError::InvalidPayload {
                message: format!("invalid codex config.toml: {e}"),
            })?;
    let previous_limit = match existing {
        Some(rec) => rec.previous_limit,
        None => doc
            .get(AUTO_COMPACT_KEY)
            .and_then(toml_edit::Item::as_integer),
    };
    let limit_i64 = i64::try_from(limit).unwrap_or(i64::MAX);
    doc[AUTO_COMPACT_KEY] = toml_value(limit_i64);
    let rendered = doc.to_string();
    if !dry_run && original.as_deref() != Some(rendered.as_str()) {
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)?;
        }
        writer::atomic_update(&target, original.as_deref(), Some(&rendered), || Ok(()))?;
    }
    Ok(AutoCompactRecord {
        path: config_path,
        file_existed,
        previous_limit,
        applied_limit: limit,
    })
}

/// Restores `model_auto_compact_token_limit` in `<agent_home>/config.toml` from `record`.
///
/// # Errors
/// Returns [`AdapterError`] if the target escapes `agent_home` or `config.toml` is invalid TOML.
pub fn restore_auto_compact_limit(
    agent_home: &Path,
    record: &AutoCompactRecord,
    dry_run: bool,
) -> Result<bool, AdapterError> {
    let config_path = agent_home.join("config.toml");
    let target = writer::safe_target(agent_home, &config_path)?;
    let Some(original) = writer::read_optional(&target)? else {
        return Ok(false);
    };
    let mut doc: DocumentMut =
        original
            .parse()
            .map_err(|e: toml_edit::TomlError| AdapterError::InvalidPayload {
                message: format!("invalid codex config.toml: {e}"),
            })?;
    let current = doc
        .get(AUTO_COMPACT_KEY)
        .and_then(toml_edit::Item::as_integer);
    if current != i64::try_from(record.applied_limit).ok() {
        return Ok(false);
    }
    if let Some(prev) = record.previous_limit {
        doc[AUTO_COMPACT_KEY] = toml_value(prev);
    } else {
        doc.remove(AUTO_COMPACT_KEY);
    }
    let rendered = doc.to_string();
    let delete_file = !record.file_existed && rendered.trim().is_empty();
    if !dry_run {
        if delete_file {
            if let Err(err) = std::fs::remove_file(&target)
                && err.kind() != std::io::ErrorKind::NotFound
            {
                return Err(err.into());
            }
        } else if rendered != original {
            writer::atomic_update(&target, Some(&original), Some(&rendered), || Ok(()))?;
        }
    }
    Ok(true)
}
