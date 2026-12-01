//! Clairic fact extraction field schema and candidate mapping.

use std::collections::{BTreeMap, BTreeSet};
use tkm_core::facts::observe::{ErrorClass, Intent, Probe};
use tkm_core::facts::{Candidate, Evidence, FactSource, Family, Params, extract, lint};
use tkm_core::model::Host;
use tkm_decide::api::{ClairicAnswer, ClairicFieldSpec};

/// Build the Clairic `fields` specification for structured repository fact extraction.
pub fn clairic_fields() -> BTreeMap<String, ClairicFieldSpec> {
    BTreeMap::from([
        (
            "form_repairs".to_owned(),
            ClairicFieldSpec {
                field_type: "list".to_owned(),
                instructions: Some(
                    "Commands that failed with a missing tool, module, script, or usage error \
                     and were repaired by a working command for the same intent in this session."
                        .to_owned(),
                ),
                nullable: None,
                items: Some(serde_json::json!({
                    "type": "object",
                    "properties": {
                        "intent": {
                            "type": "enum",
                            "enum": ["run_tests", "run_build", "run_interpreter", "package_tool"]
                        },
                        "bad_form": { "type": "text" },
                        "good_form": { "type": "text" },
                        "error": {
                            "type": "enum",
                            "enum": [
                                "module_missing",
                                "command_missing",
                                "script_missing",
                                "permission_denied",
                                "usage_error",
                                "other"
                            ]
                        }
                    }
                })),
                max_items: Some(5),
                properties: None,
                enum_values: None,
                pattern: None,
            },
        ),
        (
            "boundary_hosts".to_owned(),
            ClairicFieldSpec {
                field_type: "list".to_owned(),
                instructions: Some(
                    "External hostnames whose network fetch failed with connection refused, \
                     DNS failure, or network unreachable."
                        .to_owned(),
                ),
                nullable: None,
                items: Some(serde_json::Value::String("text".to_owned())),
                max_items: Some(5),
                properties: None,
                enum_values: None,
                pattern: None,
            },
        ),
        (
            "env_values".to_owned(),
            ClairicFieldSpec {
                field_type: "list".to_owned(),
                instructions: Some(
                    "Uppercase environment variables that were missing or wrong and then \
                     succeeded with a specific non-secret value."
                        .to_owned(),
                ),
                nullable: None,
                items: Some(serde_json::json!({
                    "type": "object",
                    "properties": {
                        "variable": { "type": "text" },
                        "good_value": { "type": "text" },
                        "bad_value": { "type": "text", "nullable": true }
                    }
                })),
                max_items: Some(5),
                properties: None,
                enum_values: None,
                pattern: None,
            },
        ),
        (
            "empty_vcs_probe".to_owned(),
            ClairicFieldSpec {
                field_type: "boolean".to_owned(),
                instructions: Some(
                    "True if git remote, branch, tag, or log probes ran and returned no refs \
                     beyond HEAD."
                        .to_owned(),
                ),
                nullable: Some(true),
                items: None,
                max_items: None,
                properties: None,
                enum_values: None,
                pattern: None,
            },
        ),
    ])
}

fn parse_intent(value: &str) -> Option<(Intent, &'static str)> {
    match value {
        "run_tests" => Some((Intent::RunTests, "run_tests")),
        "run_build" => Some((Intent::RunBuild, "run_build")),
        "run_interpreter" => Some((Intent::RunInterpreter, "run_interpreter")),
        "package_tool" => Some((Intent::PackageTool, "package_tool")),
        _ => None,
    }
}

fn parse_error_class(value: Option<&str>) -> ErrorClass {
    match value {
        Some("module_missing") => ErrorClass::ModuleMissing,
        Some("command_missing") => ErrorClass::CommandMissing,
        Some("script_missing") => ErrorClass::ScriptMissing,
        Some("permission_denied") => ErrorClass::PermissionDenied,
        _ => ErrorClass::UsageError,
    }
}

fn validated_candidate(
    id: String,
    family: Family,
    params: Params,
    host: Host,
    tool_names: &[String],
    session_id: &str,
) -> Option<Candidate> {
    let candidate = Candidate {
        id,
        family,
        scope: extract::scope_for(&params, host, tool_names),
        params,
        evidence: vec![Evidence {
            session_id: session_id.to_owned(),
            call_indices: Vec::new(),
        }],
        source: FactSource::Clairic,
    };
    lint::validate(&candidate).then_some(candidate)
}

/// Convert Clairic extraction answers into validated [`Candidate`]s marked with
/// [`FactSource::Clairic`]. Any candidate failing `lint::validate` is dropped.
pub fn candidates_from_clairic(
    answers: &BTreeMap<String, ClairicAnswer>,
    host: Host,
    tool_names: &[String],
    session_id: &str,
) -> Vec<Candidate> {
    let mut out = Vec::new();

    if let Some(ans) = answers.get("form_repairs")
        && ans.valid != Some(false)
        && let Some(items) = ans.value.as_array()
    {
        for item in items {
            let Some(intent_str) = item.get("intent").and_then(serde_json::Value::as_str) else {
                continue;
            };
            let Some((intent, intent_slug)) = parse_intent(intent_str) else {
                continue;
            };
            let Some(bad_form) = item.get("bad_form").and_then(serde_json::Value::as_str) else {
                continue;
            };
            let Some(good_form) = item.get("good_form").and_then(serde_json::Value::as_str) else {
                continue;
            };
            let error = parse_error_class(item.get("error").and_then(serde_json::Value::as_str));
            let params = Params {
                intent: Some(intent),
                bad_form: bad_form.trim().to_owned(),
                forms: BTreeMap::from([(good_form.trim().to_owned(), 1)]),
                errors: BTreeMap::from([(error, 1)]),
                ..Params::default()
            };
            let id = format!("form_repair:{intent_slug}:{}", params.bad_form);
            if let Some(c) =
                validated_candidate(id, Family::FormRepair, params, host, tool_names, session_id)
            {
                out.push(c);
            }
        }
    }

    if let Some(ans) = answers.get("boundary_hosts")
        && ans.valid != Some(false)
        && let Some(items) = ans.value.as_array()
    {
        let mut hosts = BTreeMap::new();
        for item in items {
            if let Some(h) = item.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                *hosts.entry(h.to_owned()).or_insert(0) += 1;
            }
        }
        if !hosts.is_empty()
            && let Some(c) = validated_candidate(
                "boundary:fetch_remote".to_owned(),
                Family::Boundary,
                Params {
                    hosts,
                    ..Params::default()
                },
                host,
                tool_names,
                session_id,
            )
        {
            out.push(c);
        }
    }

    if let Some(ans) = answers.get("env_values")
        && ans.valid != Some(false)
        && let Some(items) = ans.value.as_array()
    {
        for item in items {
            let Some(var) = item.get("variable").and_then(serde_json::Value::as_str) else {
                continue;
            };
            let Some(good) = item.get("good_value").and_then(serde_json::Value::as_str) else {
                continue;
            };
            let mut bad = BTreeMap::new();
            if let Some(bad_val) = item
                .get("bad_value")
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                bad.insert(bad_val.to_owned(), 1);
            }
            let variable = var.trim().to_owned();
            let id = format!("env_value:{variable}");
            let params = Params {
                variable,
                good: BTreeMap::from([(good.trim().to_owned(), 1)]),
                bad,
                ..Params::default()
            };
            if let Some(c) =
                validated_candidate(id, Family::EnvValue, params, host, tool_names, session_id)
            {
                out.push(c);
            }
        }
    }

    if let Some(ans) = answers.get("empty_vcs_probe")
        && ans.valid != Some(false)
        && ans.value.as_bool() == Some(true)
        && let Some(c) = validated_candidate(
            "empty_probe:vcs_refs".to_owned(),
            Family::EmptyProbe,
            Params {
                probes: BTreeSet::from([Probe::Remote]),
                ..Params::default()
            },
            host,
            tool_names,
            session_id,
        )
    {
        out.push(c);
    }

    out
}
