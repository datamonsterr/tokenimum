//! Read-only repository reports, with explicit time for deterministic callers.
#![allow(clippy::too_many_lines)]

pub(crate) mod report;
use super::why;
use crate::{
    cli::StatusArgs,
    ctx::Ctx,
    daemon::{self, DaemonState},
    error::CliError,
};
use serde::Serialize;
use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::process::ExitCode;
use tkm_config::config::EffectiveConfig;
use tkm_core::explain::ActionKind;
use tkm_core::ledger::{SavingsEstimate, SavingsSession, estimate_savings};
use tkm_core::model::{Host, RepoKey, Timestamp};
use tkm_store::{EventRecord, FactState, Store, StoreError};

#[derive(Serialize)]
struct StatusReport {
    daemon: DaemonReport,
    preset: String,
    adapters: Vec<AdapterReport>,
    repositories: Vec<RepoReport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    keepalive: Option<KeepaliveReport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    routing: Option<RoutingReport>,
}
#[derive(Serialize)]
struct RoutingReport {
    routed_turns: u64,
    total_turns: u64,
    net_estimated_saving_usd: f64,
    total_realized_cost_usd: f64,
}
#[derive(Serialize)]
struct KeepaliveReport {
    pings: u64,
    gross_cost_usd: f64,
    unknown_cost_pings: u64,
    realized_saving_usd: f64,
    net_saving_usd: f64,
    refused_sessions: Vec<RefusedKeepaliveSession>,
}
#[derive(Serialize)]
struct RefusedKeepaliveSession {
    session_key: String,
    login_kind: String,
    reason: String,
}
#[derive(Serialize)]
struct DaemonReport {
    state: String,
    version: String,
    uptime: String,
}
#[derive(Serialize)]
struct AdapterReport {
    name: String,
    enabled: bool,
    reason: String,
}
#[derive(Serialize)]
struct RepoReport {
    repo_key: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    config_source: Option<&'static str>,
    harnesses: Vec<HarnessReport>,
    facts: FactCounts,
    loop_guard: LoopReport,
    pruning: PruneReport,
    spend: SpendReport,
    context_budget: ContextBudgetReport,
    savings: Vec<HostSavings>,
    last_actions: Vec<ActionReport>,
}
#[derive(Serialize)]
struct ContextBudgetReport {
    enabled: bool,
    threshold_tokens: i64,
    crossings: usize,
    state_writes: usize,
    compactions: usize,
    warnings: usize,
    sessions: Vec<ContextSessionReport>,
}
#[derive(Serialize)]
struct ContextSessionReport {
    host: String,
    session_id: String,
    context_tokens: Option<u64>,
}
#[derive(Serialize)]
struct HarnessReport {
    host: String,
    level: String,
    enabled: bool,
    reason: String,
    last_event: String,
    events_missing: Vec<String>,
    coverage: String,
}
#[derive(Serialize)]
struct FactCounts {
    active: usize,
    candidates: usize,
    retired_last_7_days: usize,
    #[serde(skip_serializing_if = "is_zero")]
    model_extracted: usize,
}
#[allow(clippy::trivially_copy_pass_by_ref)] // Required signature for serde skip_serializing_if.
fn is_zero(n: &usize) -> bool {
    *n == 0
}
#[derive(Serialize)]
struct LoopReport {
    mode: String,
    envelopes: Vec<EnvelopeReport>,
    redirects_last_7_days: usize,
    escalations_last_7_days: usize,
}
#[derive(Serialize)]
struct EnvelopeReport {
    host: String,
    calls: Option<f64>,
    samples: usize,
}
#[derive(Serialize)]
struct PruneReport {
    mode: String,
    pending_proposals: usize,
}
#[derive(Serialize)]
struct SpendReport {
    decisions_today_usd: f64,
    daily_cap_usd: f64,
    scope: &'static str,
    unknown_session_costs: usize,
    unknown_decision_costs_today: usize,
}
#[derive(Serialize)]
struct HostSavings {
    host: String,
    estimate: Option<SavingsEstimate>,
}
#[derive(Serialize)]
struct ActionReport {
    event_id: i64,
    time: String,
    explanation: String,
}

/// Execute `tkm status` using the current UTC time.
///
/// # Errors
/// Returns an error on configuration, database or output failures.
pub fn run(ctx: &mut Ctx<'_>, args: &StatusArgs) -> Result<ExitCode, CliError> {
    run_at(ctx, args, report::now_ms())
}

/// Execute `tkm status` with a caller-supplied Unix-millisecond clock.
///
/// # Errors
/// Returns an error on configuration, database or output failures.
pub fn run_at(ctx: &mut Ctx<'_>, args: &StatusArgs, now_ms: i64) -> Result<ExitCode, CliError> {
    let store = match report::read_store(ctx) {
        Ok(store) => store,
        Err(CliError::MissingDatabase(_)) => {
            if args.json {
                writeln!(
                    ctx.stdout,
                    "{{\"message\":\"No database yet; run tkm init.\",\"repositories\":[]}}"
                )?;
            } else {
                writeln!(ctx.stdout, "No database yet; run tkm init.")?;
            }
            return Ok(ExitCode::SUCCESS);
        }
        Err(error) => return Err(error),
    };
    let config = ctx.load_config()?;
    let daemon = match daemon::probe(&ctx.paths) {
        DaemonState::Running {
            daemon_version,
            started_at_ms,
            ..
        } => DaemonReport {
            state: "running".into(),
            version: daemon_version.unwrap_or_else(|| "unknown".into()),
            uptime: started_at_ms.filter(|start| *start <= now_ms).map_or_else(
                || "unknown".into(),
                |start| format!("{}s", now_ms.saturating_sub(start) / 1000),
            ),
        },
        DaemonState::Down { .. } => DaemonReport {
            state: "down (read-only DB)".into(),
            version: "unknown".into(),
            uptime: "unknown".into(),
        },
    };
    let adapters = super::init_integrations::adapter_reports(ctx, &config)
        .into_iter()
        .map(|report| AdapterReport {
            name: report.name,
            enabled: report.enabled,
            reason: report.reason,
        })
        .collect();
    let keys = if args.all {
        store
            .list_repos()
            .map_err(|e| report::store_error(ctx, e))?
            .into_iter()
            .map(|r| r.repo_key)
            .collect()
    } else {
        vec![ctx.repo.key.clone()]
    };
    let events = store
        .list_recent_events(-1)
        .map_err(|e| report::store_error(ctx, e))?;
    let day_start = now_ms.saturating_sub(now_ms.rem_euclid(86_400_000));
    let legacy_max = store
        .legacy_spend_max_id()
        .map_err(|e| report::store_error(ctx, e))?;
    let legacy = store
        .list_recent_decisions(-1)
        .map_err(|e| report::store_error(ctx, e))?;
    let attempts = store
        .list_spend_attempts()
        .map_err(|e| report::store_error(ctx, e))?;
    let is_today = |time: i64| time >= day_start && time <= now_ms;
    let legacy_max = if attempts.is_empty() {
        i64::MAX
    } else {
        legacy_max
    };
    let legacy_cost: f64 = legacy
        .iter()
        .filter(|d| {
            (d.id <= legacy_max || matches!(d.purpose.as_str(), "models_probe" | "doctor_probe"))
                && d.created_at.is_some_and(|t| is_today(t.0))
        })
        .filter_map(|d| d.cost_usd)
        .sum();
    let today_attempts: Vec<_> = attempts
        .iter()
        .filter(|row| {
            row.get("ts_ms")
                .and_then(serde_json::Value::as_i64)
                .is_some_and(is_today)
        })
        .collect();
    let today = legacy_cost
        + today_attempts
            .iter()
            .filter_map(|row| row.get("cost_usd").and_then(serde_json::Value::as_f64))
            .filter(|cost| cost.is_finite() && *cost >= 0.0)
            .sum::<f64>()
        + 0.0;
    let unknown_decision_costs_today = legacy
        .iter()
        .filter(|d| {
            (d.id <= legacy_max || matches!(d.purpose.as_str(), "models_probe" | "doctor_probe"))
                && d.created_at.is_some_and(|t| is_today(t.0))
                && d.cost_usd.is_none()
        })
        .count()
        + today_attempts
            .iter()
            .filter(|row| {
                row.get("cost_usd")
                    .and_then(serde_json::Value::as_f64)
                    .is_none()
            })
            .count();
    let mut repositories = Vec::new();
    let redactor = report::redactor(ctx);
    for repo in &keys {
        let (repo_config, source) = if args.all {
            let root = checkout(ctx, &store, repo)?;
            let source = if root.is_some() {
                "global + repository"
            } else {
                "global only (checkout unknown)"
            };
            (ctx.load_config_for_repo(root)?, Some(source))
        } else {
            (ctx.load_config()?, None)
        };
        let mut report = repo_report(
            &store,
            repo,
            &repo_config,
            &events,
            now_ms,
            today,
            unknown_decision_costs_today,
            &redactor,
        )
        .map_err(|e| report::store_error(ctx, e))?;
        report.config_source = source;
        repositories.push(report);
    }
    let keepalive = if config.get_bool("features.cache_keepalive") == Some(true) {
        let totals = store
            .keepalive_totals()
            .map_err(|e| report::store_error(ctx, e))?;
        let sessions = store
            .list_keepalive_sessions()
            .map_err(|e| report::store_error(ctx, e))?;
        let refused_sessions = sessions
            .into_iter()
            .filter(|s| s.status == "refused")
            .map(|s| RefusedKeepaliveSession {
                session_key: s.session_key,
                login_kind: s.login_kind,
                reason: s.reason.unwrap_or_else(|| "refused".to_owned()),
            })
            .collect();
        Some(KeepaliveReport {
            pings: totals.pings,
            gross_cost_usd: totals.gross_cost_usd,
            unknown_cost_pings: totals.unknown_cost_pings,
            realized_saving_usd: totals.realized_saving_usd,
            net_saving_usd: totals.net_saving_usd,
            refused_sessions,
        })
    } else {
        None
    };
    let routing = if config.get_bool("features.model_routing") == Some(true) {
        let totals = store
            .routing_totals()
            .map_err(|e| report::store_error(ctx, e))?;
        Some(RoutingReport {
            routed_turns: totals.routed_turns,
            total_turns: totals.total_turns,
            net_estimated_saving_usd: totals.net_estimated_saving_usd,
            total_realized_cost_usd: totals.total_realized_cost_usd,
        })
    } else {
        None
    };
    let report = StatusReport {
        daemon,
        preset: config.get_str("preset").unwrap_or("balanced").into(),
        adapters,
        repositories,
        keepalive,
        routing,
    };
    let output = if args.json {
        serde_json::to_string_pretty(&report).map_err(report::json_error)? + "\n"
    } else {
        render(&report)
    };
    ctx.stdout.write_all(output.as_bytes())?;
    Ok(ExitCode::SUCCESS)
}

fn checkout(
    ctx: &Ctx<'_>,
    store: &Store,
    repo: &RepoKey,
) -> Result<Option<std::path::PathBuf>, CliError> {
    use tkm_config::repo::{IdentitySource, repo_identity};
    let mut paths = vec![ctx.cwd.clone()];
    paths.extend(
        store
            .list_sessions_by_repo(repo, -1)
            .map_err(|e| report::store_error(ctx, e))?
            .into_iter()
            .map(|s| s.cwd),
    );
    let home = super::init::state::home(ctx).ok();
    let ceilings = super::init::state::env(ctx, "GIT_CEILING_DIRECTORIES").unwrap_or_default();
    for path in paths {
        if path.is_dir() {
            let identity = repo_identity(&path, ceilings, home.as_deref());
            if identity.key == *repo && identity.how != IdentitySource::Dir {
                return Ok(Some(identity.root));
            }
        }
    }
    Ok(None)
}

#[expect(
    clippy::too_many_arguments,
    reason = "report requires the resolved context"
)]
fn repo_report(
    store: &Store,
    repo: &RepoKey,
    config: &EffectiveConfig,
    events: &[EventRecord],
    now: i64,
    today: f64,
    unknown_decision_costs_today: usize,
    redactor: &tkm_decide::redact::Redactor,
) -> Result<RepoReport, StoreError> {
    let sessions = store.list_sessions_by_repo(repo, -1)?;
    let ids: BTreeSet<_> = sessions.iter().map(|s| s.id).collect();
    let events: Vec<_> = events
        .iter()
        .filter(|e| ids.contains(&e.session_id))
        .collect();
    let recent = |time: Option<Timestamp>| {
        time.is_some_and(|t| t.0 >= now.saturating_sub(7 * 86_400_000) && t.0 <= now)
    };
    let facts = store.list_facts(repo, None)?;
    let installs = store.list_installs()?;
    let hosts: BTreeSet<_> = sessions
        .iter()
        .map(|s| s.key.host.as_str())
        .chain(installs.iter().map(|i| i.host.as_str()))
        .collect();
    let mut harnesses = Vec::new();
    let mut envelopes = Vec::new();
    let mut savings = Vec::new();
    let mut samples = Vec::new();
    let mut unknown_session_costs = 0;
    let mut pending_tools = 0;
    let prune_config = tkm_core::prune::PruneConfig {
        evidence_prompts: u64::try_from(config.get_int("prune.evidence_prompts").unwrap_or(10))
            .unwrap_or(10),
        min_sessions: u64::try_from(config.get_int("prune.min_sessions").unwrap_or(2)).unwrap_or(2),
        sessions_any: u64::try_from(config.get_int("prune.sessions_any").unwrap_or(5)).unwrap_or(5),
        ..tkm_core::prune::PruneConfig::default()
    };
    let mut applied = Vec::new();
    for session in &sessions {
        applied.extend(store.list_denylist(&session.cwd)?);
    }

    for session in &sessions {
        if let Some(ledger) = store.get_ledger(session.id)? {
            if let (Some(priced_cost), Some(overhead_cost)) =
                (ledger.priced_cost, ledger.overhead_cost)
            {
                samples.push(SavingsSession {
                    repo: repo.clone(),
                    host: session.key.host,
                    started: session.started,
                    shadow: session.shadow,
                    cost: priced_cost + overhead_cost,
                });
            } else {
                unknown_session_costs += 1;
            }
        }
    }
    let first_action = events
        .iter()
        .filter(|e| {
            why::action_kind(e).is_some()
                && e.inputs.get("shadow").and_then(serde_json::Value::as_bool) != Some(true)
        })
        .filter_map(|e| e.created_at)
        .min_by_key(|t| t.0);
    for host in hosts {
        let Ok(host_id) = host.parse::<Host>() else {
            continue;
        };
        let host_sessions: Vec<_> = sessions.iter().filter(|s| s.key.host == host_id).collect();
        let host_ids: BTreeSet<_> = host_sessions.iter().map(|s| s.id).collect();
        let seen: Vec<_> = events
            .iter()
            .filter(|e| host_ids.contains(&e.session_id) && e.kind == "hook.seen")
            .collect();
        let names: BTreeSet<_> = seen
            .iter()
            .filter_map(|e| e.inputs.get("native").and_then(serde_json::Value::as_str))
            .collect();
        let missing = tkm_hosts::probe::expected_events(host_id)
            .iter()
            .filter(|e| e.required && !names.contains(e.native))
            .map(|e| e.native.to_owned())
            .collect();
        harnesses.push(HarnessReport {
            host: host.into(),
            level: host_sessions
                .first()
                .map_or("unknown", |s| s.integration_level.as_str())
                .into(),
            enabled: config
                .get_bool(&format!("hosts.{host}.enabled"))
                .unwrap_or(true),
            reason: if config.get_bool(&format!("hosts.{host}.enabled")) == Some(false) {
                "disabled in configuration"
            } else {
                "enabled in configuration"
            }
            .into(),
            last_event: report::time(seen.iter().filter_map(|e| e.created_at).max_by_key(|t| t.0)),
            events_missing: missing,
            coverage: if seen.is_empty() {
                "unknown (no hook observations)"
            } else {
                "observed"
            }
            .into(),
        });
        if config.get_str("prune.mode") != Some("off") {
            for evidence in store.list_tool_evidence(repo, host_id)? {
                let counts = tkm_core::prune::ToolEvidence {
                    prompts: u64::from(evidence.prompts_unused),
                    sessions: u64::from(evidence.sessions_unused),
                    ..tkm_core::prune::ToolEvidence::default()
                };
                if evidence.last_used.is_none()
                    && tkm_core::prune::eligible(&counts, &prune_config)
                    && !tkm_core::prune::is_protected(&evidence.tool, host_id, &prune_config)
                    && !applied
                        .iter()
                        .any(|a| a.host == host_id && a.tool == evidence.tool && !a.restored)
                {
                    pending_tools += 1;
                }
            }
        }
        let lengths = store.envelope_samples(repo, host_id)?;
        envelopes.push(EnvelopeReport {
            host: host.into(),
            calls: envelope(&lengths, config),
            samples: lengths.len(),
        });
        savings.push(HostSavings {
            host: host.into(),
            estimate: estimate_savings(&samples, repo, host_id, first_action),
        });
    }
    let pending = events
        .iter()
        .filter(|e| why::action_kind(e) == Some(ActionKind::DenyListProposal))
        .filter(|proposal| {
            !events.iter().any(|later| {
                later.id > proposal.id
                    && later.session_id == proposal.session_id
                    && matches!(
                        why::action_kind(later),
                        Some(ActionKind::DenyListWrite | ActionKind::Restore)
                    )
            })
        })
        .count();
    let mut actions = Vec::new();
    for event in events
        .iter()
        .filter(|e| why::action_kind(e).is_some())
        .take(5)
    {
        if let Some(session) = sessions.iter().find(|s| s.id == event.session_id)
            && let Some(explanation) = why::explanation(store, event, session, redactor)?
        {
            let rendered = tkm_core::explain::render(&explanation);
            let summary = rendered
                .split("What happened: ")
                .nth(1)
                .and_then(|s| s.split("\n\nWhy:").next())
                .unwrap_or_default();
            actions.push(ActionReport {
                event_id: event.id,
                time: report::time(event.created_at),
                explanation: report::line(summary),
            });
        }
    }
    Ok(RepoReport {
        repo_key: repo.0.clone(),
        config_source: None,
        harnesses,
        facts: FactCounts {
            active: facts
                .iter()
                .filter(|f| f.state == FactState::Active)
                .count(),
            candidates: facts
                .iter()
                .filter(|f| f.state == FactState::Candidate)
                .count(),
            retired_last_7_days: facts
                .iter()
                .filter(|f| f.state == FactState::Retired && recent(f.state_changed_at))
                .count(),
            model_extracted: facts
                .iter()
                .filter(|f| {
                    f.state != FactState::Retired
                        && f.text_params
                            .get("source")
                            .and_then(serde_json::Value::as_str)
                            == Some("clairic")
                })
                .count(),
        },
        loop_guard: LoopReport {
            mode: config.get_str("loop.mode").unwrap_or("off").into(),
            envelopes,
            redirects_last_7_days: events
                .iter()
                .filter(|e| recent(e.created_at) && e.kind == "loop.redirect")
                .count(),
            escalations_last_7_days: events
                .iter()
                .filter(|e| recent(e.created_at) && e.kind == "loop.escalation")
                .count(),
        },
        pruning: PruneReport {
            mode: config.get_str("prune.mode").unwrap_or("off").into(),
            pending_proposals: pending.max(pending_tools),
        },
        spend: SpendReport {
            decisions_today_usd: today,
            daily_cap_usd: config.get_float("decide.budget_daily_usd").unwrap_or(0.0),
            scope: "global",
            unknown_session_costs,
            unknown_decision_costs_today,
        },
        context_budget: ContextBudgetReport {
            enabled: config.get_bool("features.context_budget").unwrap_or(false),
            threshold_tokens: config
                .get_int("context_budget.threshold_tokens")
                .unwrap_or(100_000),
            crossings: events
                .iter()
                .filter(|e| e.kind == "context_budget.crossed")
                .count(),
            state_writes: events
                .iter()
                .filter(|e| e.kind == "context_budget.state_written")
                .count(),
            compactions: events
                .iter()
                .filter(|e| e.kind == "context_budget.compacted")
                .count(),
            warnings: events
                .iter()
                .filter(|e| e.kind == "context_budget.warning")
                .count(),
            sessions: sessions
                .iter()
                .filter(|s| s.ended.is_none() || s.context_tokens.is_some())
                .take(5)
                .map(|s| ContextSessionReport {
                    host: s.key.host.as_str().into(),
                    session_id: s.key.session_id.clone(),
                    context_tokens: s.context_tokens,
                })
                .collect(),
        },
        savings,
        last_actions: actions,
    })
}
fn envelope(samples: &[u32], config: &EffectiveConfig) -> Option<f64> {
    if samples.is_empty()
        || i64::try_from(samples.len()).ok()? < config.get_int("loop.envelope_min_samples")?
    {
        return None;
    }
    let mut sorted = samples.to_vec();
    sorted.sort_unstable();
    let last = u32::try_from(sorted.len() - 1).ok()?;
    let percentile = u32::try_from(config.get_int("loop.envelope_pct")?).ok()?;
    let margin = config.get_float("loop.envelope_margin")?;
    if percentile > 100 || !margin.is_finite() || margin <= 0.0 {
        return None;
    }
    let index = f64::from(percentile) / 100.0 * f64::from(last);
    let lo = (0..=last).take_while(|n| f64::from(*n) <= index).last()?;
    let lower = f64::from(*sorted.get(usize::try_from(lo).ok()?)?);
    let upper = f64::from(*sorted.get(usize::try_from((lo + 1).min(last)).ok()?)?);
    let value = (lower + (index - f64::from(lo)) * (upper - lower)) * margin;
    (value.is_finite() && value > 0.0).then_some(value)
}
fn render(report: &StatusReport) -> String {
    let mut text = format!(
        "Daemon: {}; version {}; uptime {}\nPreset: {}\n",
        report.daemon.state,
        report::line(&report.daemon.version),
        report.daemon.uptime,
        report.preset
    );
    let adapters = report
        .adapters
        .iter()
        .map(|a| {
            format!(
                "{} {} ({})",
                a.name,
                if a.enabled { "on" } else { "off" },
                a.reason
            )
        })
        .collect::<Vec<_>>()
        .join("; ");
    let _ = writeln!(
        text,
        "Adapters: {}",
        if adapters.is_empty() {
            "none"
        } else {
            &adapters
        }
    );
    if let Some(ka) = &report.keepalive {
        let _ = writeln!(
            text,
            "Keep-alive: {} pings, ${:.4} gross cost, ${:.4} realized savings, ${:.4} net",
            ka.pings, ka.gross_cost_usd, ka.realized_saving_usd, ka.net_saving_usd
        );
        for refused in &ka.refused_sessions {
            let _ = writeln!(
                text,
                "  Refused {}: {} ({})",
                report::line(&refused.session_key),
                report::line(&refused.login_kind),
                report::line(&refused.reason)
            );
        }
    }
    if let Some(rt) = &report.routing {
        let _ = writeln!(
            text,
            "Model routing: {} routed turns ({} total), ${:.4} net estimated saving",
            rt.routed_turns, rt.total_turns, rt.net_estimated_saving_usd
        );
    }
    for repo in &report.repositories {
        let _ = writeln!(text, "Repository: {}", report::line(&repo.repo_key));
        if let Some(source) = repo.config_source {
            let _ = writeln!(text, "  Configuration: {source}");
        }
        if repo.harnesses.is_empty() {
            text.push_str("  Harnesses: none observed\n");
        }
        for host in &repo.harnesses {
            let missing = host.events_missing.join(", ");
            let _ = writeln!(
                text,
                "  Harness {}: {}; {} ({}); last event {}; missing {}; {}",
                host.host,
                report::line(&host.level),
                if host.enabled { "on" } else { "off" },
                host.reason,
                host.last_event,
                if missing.is_empty() { "none" } else { &missing },
                host.coverage
            );
        }
        let f = &repo.facts;
        if f.model_extracted > 0 {
            let _ = writeln!(
                text,
                "  Facts: {} active, {} candidates, {} retired in last 7 days ({} model-extracted)",
                f.active, f.candidates, f.retired_last_7_days, f.model_extracted
            );
        } else {
            let _ = writeln!(
                text,
                "  Facts: {} active, {} candidates, {} retired in last 7 days",
                f.active, f.candidates, f.retired_last_7_days
            );
        }
        let l = &repo.loop_guard;
        let envelopes = l
            .envelopes
            .iter()
            .map(|e| {
                format!(
                    "{} {} (n={})",
                    e.host,
                    e.calls
                        .map_or_else(|| "unknown".into(), |v| format!("{v:.1}")),
                    e.samples
                )
            })
            .collect::<Vec<_>>()
            .join(", ");
        let _ = writeln!(
            text,
            "  Loop guard: {}; envelope {}; {} redirects, {} escalations in last 7 days",
            l.mode,
            if envelopes.is_empty() {
                "unknown"
            } else {
                &envelopes
            },
            l.redirects_last_7_days,
            l.escalations_last_7_days
        );
        let _ = writeln!(
            text,
            "  Pruning: {}; {} pending proposals",
            repo.pruning.mode, repo.pruning.pending_proposals
        );
        let _ = writeln!(
            text,
            "  Spend: ${:.6} decisions today / ${:.6} daily cap ({})",
            repo.spend.decisions_today_usd, repo.spend.daily_cap_usd, repo.spend.scope
        );
        let cb = &repo.context_budget;
        let _ = writeln!(
            text,
            "  Context budget: {} (threshold {}); {} crossings, {} state files, {} compactions",
            if cb.enabled { "on" } else { "off" },
            cb.threshold_tokens,
            cb.crossings,
            cb.state_writes,
            cb.compactions,
        );
        if cb.warnings > 0 {
            let _ = writeln!(
                text,
                "  Context budget warning: {} crossing(s) on host without live injection channel",
                cb.warnings
            );
        }
        for s in &cb.sessions {
            if let Some(tokens) = s.context_tokens {
                let _ = writeln!(
                    text,
                    "  Session {}:{}: {} context tokens",
                    s.host, s.session_id, tokens
                );
            }
        }
        if repo.spend.unknown_decision_costs_today > 0 {
            let _ = writeln!(
                text,
                "  Decision cost: unknown for {} attempts today",
                repo.spend.unknown_decision_costs_today
            );
        }
        if repo.spend.unknown_session_costs > 0 {
            let _ = writeln!(
                text,
                "  Session cost: unknown for {} sessions",
                repo.spend.unknown_session_costs
            );
        }
        if repo.savings.is_empty() {
            text.push_str("  Savings: no priced sessions (baseline 0, treatment 0)\n");
        }
        for savings in &repo.savings {
            if let Some(estimate) = &savings.estimate {
                let _ = writeln!(
                    text,
                    "  Savings {}: {} (baseline {}, treatment {}); 95% interval {}",
                    savings.host,
                    estimate
                        .difference
                        .map_or_else(|| "unknown".into(), |n| format!("${n:.6}")),
                    estimate.baseline_count,
                    estimate.treatment_count,
                    estimate.band.map_or_else(
                        || "unknown".into(),
                        |b| format!("${:.6} to ${:.6}", b.lower, b.upper)
                    )
                );
            } else {
                let _ = writeln!(
                    text,
                    "  Savings {}: unavailable (invalid cost samples)",
                    savings.host
                );
            }
        }
        if repo.last_actions.is_empty() {
            text.push_str("  Last actions: none\n");
        }
        for action in &repo.last_actions {
            let _ = writeln!(
                text,
                "  Event {} ({}): {}",
                action.event_id, action.time, action.explanation
            );
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(adapters: Vec<AdapterReport>, missing: Vec<String>) -> StatusReport {
        StatusReport {
            daemon: DaemonReport {
                state: "running".into(),
                version: "0".into(),
                uptime: "1s".into(),
            },
            preset: "balanced".into(),
            adapters,
            keepalive: None,
            routing: None,
            repositories: vec![RepoReport {
                repo_key: "r".into(),
                config_source: None,
                harnesses: vec![HarnessReport {
                    host: "claude".into(),
                    level: "hooks".into(),
                    enabled: true,
                    reason: "ok".into(),
                    last_event: "now".into(),
                    events_missing: missing,
                    coverage: "observed".into(),
                }],
                facts: FactCounts {
                    active: 0,
                    candidates: 0,
                    retired_last_7_days: 0,
                    model_extracted: 0,
                },
                loop_guard: LoopReport {
                    mode: "shadow".into(),
                    envelopes: vec![],
                    redirects_last_7_days: 0,
                    escalations_last_7_days: 0,
                },
                pruning: PruneReport {
                    mode: "shadow".into(),
                    pending_proposals: 0,
                },
                context_budget: ContextBudgetReport {
                    enabled: false,
                    threshold_tokens: 100_000,
                    crossings: 0,
                    state_writes: 0,
                    compactions: 0,
                    warnings: 0,
                    sessions: vec![],
                },
                spend: SpendReport {
                    decisions_today_usd: 0.0,
                    daily_cap_usd: 0.0,
                    scope: "repo",
                    unknown_session_costs: 0,
                    unknown_decision_costs_today: 0,
                },
                savings: vec![],
                last_actions: vec![],
            }],
        }
    }

    #[test]
    fn empty_lists_render_as_none() {
        let text = render(&report(vec![], vec![]));
        assert!(text.contains("missing none; observed"), "{text}");
        assert!(text.contains("Adapters: none\n"), "{text}");
    }

    #[test]
    fn missing_events_are_listed() {
        let text = render(&report(vec![], vec!["a".into(), "b".into()]));
        assert!(text.contains("missing a, b; observed"), "{text}");
    }

    #[test]
    fn routing_report_renders_when_present() {
        let mut rep = report(vec![], vec![]);
        rep.routing = Some(RoutingReport {
            routed_turns: 4,
            total_turns: 7,
            net_estimated_saving_usd: 0.1234,
            total_realized_cost_usd: 0.5678,
        });
        let text = render(&rep);
        assert!(
            text.contains("Model routing: 4 routed turns (7 total), $0.1234 net estimated saving"),
            "{text}"
        );
    }
}
