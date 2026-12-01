//! Per-harness proxy opt-in and keep-alive session status (`tkm proxy`).

use std::path::PathBuf;
use std::process::ExitCode;

use serde::Serialize;
use tkm_config::config::{ConfigFile, Layer};
use tkm_proto::Host;
use tkm_store::{KeepaliveSessionRecord, KeepaliveTotals};

use super::init::state;
use crate::{
    cli::{ProxyArgs, ProxyCommand},
    ctx::Ctx,
    daemon::{self, DaemonState},
    error::CliError,
};

#[derive(Serialize)]
struct ProxyStatusJson {
    feature_enabled: bool,
    hosts: Vec<String>,
    port: i64,
    daemon_running: bool,
    totals: KeepaliveTotalsJson,
    sessions: Vec<SessionJson>,
}

#[derive(Serialize)]
struct KeepaliveTotalsJson {
    pings: u64,
    gross_cost_usd: f64,
    unknown_cost_pings: u64,
    realized_saving_usd: f64,
    net_saving_usd: f64,
}

#[derive(Serialize)]
struct SessionJson {
    session_key: String,
    host: String,
    login_kind: String,
    status: String,
    reason: Option<String>,
    ttl_seconds: Option<i64>,
    pings: i64,
    last_seen_at: i64,
    last_ping_at: Option<i64>,
}

/// Execute `tkm proxy`.
///
/// # Errors
/// Returns usage, configuration, database, or filesystem errors.
pub fn run(ctx: &mut Ctx<'_>, args: &ProxyArgs) -> Result<ExitCode, CliError> {
    match &args.command {
        ProxyCommand::Enable {
            host,
            home,
            dry_run,
        } => enable(ctx, *host, home.as_deref(), *dry_run),
        ProxyCommand::Disable {
            host,
            home,
            dry_run,
        } => disable(ctx, *host, home.as_deref(), *dry_run),
        ProxyCommand::Status { json } => status(ctx, *json),
    }
}

fn resolve_home(
    ctx: &Ctx<'_>,
    host: Host,
    explicit: Option<&std::path::Path>,
) -> Result<PathBuf, CliError> {
    if host != Host::Claude {
        return Err(CliError::Usage(format!(
            "cache keep-alive proxy is only supported for claude (got {})",
            host.as_str()
        )));
    }
    if let Some(dir) = explicit {
        return Ok(if dir.is_absolute() {
            dir.to_path_buf()
        } else {
            ctx.cwd.join(dir)
        });
    }
    let home = state::home(ctx)?;
    Ok(state::host_home(&home, host))
}

fn enable(
    ctx: &mut Ctx<'_>,
    host: Host,
    explicit_home: Option<&std::path::Path>,
    dry_run: bool,
) -> Result<ExitCode, CliError> {
    let agent_home = resolve_home(ctx, host, explicit_home)?;
    let config = ctx.load_config()?;
    let port = config.get_int("proxy.port").unwrap_or(7879);
    let base_url = format!("http://127.0.0.1:{port}");

    let report = tkm_hosts::claude::enable_proxy(&agent_home, &base_url, dry_run)
        .map_err(state::adapter_error)?;

    if !dry_run {
        let mut global = ConfigFile::load(ctx.paths.global_config.clone(), Layer::Global)?;
        let mut hosts = config
            .get_list("keepalive.hosts")
            .map_or_else(Vec::new, <[String]>::to_vec);
        let host_name = host.as_str().to_owned();
        if !hosts.contains(&host_name) {
            hosts.push(host_name);
        }
        let encoded = serde_json::to_string(&hosts).map_err(state::failure)?;
        global.set("keepalive.hosts", &encoded)?;
        global.save()?;

        let store = daemon::open_db_for_write(&ctx.paths)?;
        let mut record = store
            .get_install(host, &agent_home)
            .map_err(state::failure)?
            .unwrap_or_else(|| state::empty_record(host, &agent_home));
        let mut manifest = state::metadata(&record)?;
        manifest.proxy = true;
        state::set_metadata(&mut record, &manifest)?;
        for path in &report.changed_files {
            state::extend_paths(&mut record.files_written, [path.clone()]);
        }
        store.upsert_install(&record).map_err(state::failure)?;
    }

    writeln!(
        ctx.stdout,
        "ok {} proxy enabled -> {base_url}{}",
        host.as_str(),
        if dry_run { " (dry-run)" } else { "" }
    )?;
    writeln!(
        ctx.stdout,
        "Warning: {} now depends on tkmd running on {base_url} while ANTHROPIC_BASE_URL is set. Stop or uninstall with `tkm proxy disable {}`.",
        host.as_str(),
        host.as_str()
    )?;
    if config.get_bool("features.cache_keepalive") != Some(true) {
        writeln!(
            ctx.stdout,
            "Note: features.cache_keepalive is currently off; enable it with: tkm features on cache_keepalive"
        )?;
    }
    Ok(ExitCode::SUCCESS)
}

fn disable(
    ctx: &mut Ctx<'_>,
    host: Host,
    explicit_home: Option<&std::path::Path>,
    dry_run: bool,
) -> Result<ExitCode, CliError> {
    let agent_home = resolve_home(ctx, host, explicit_home)?;
    tkm_hosts::claude::disable_proxy(&agent_home, dry_run).map_err(state::adapter_error)?;

    if !dry_run {
        let config = ctx.load_config()?;
        let mut global = ConfigFile::load(ctx.paths.global_config.clone(), Layer::Global)?;
        let mut hosts = config
            .get_list("keepalive.hosts")
            .map_or_else(Vec::new, <[String]>::to_vec);
        if hosts.iter().any(|h| h == host.as_str()) {
            hosts.retain(|h| h != host.as_str());
            if hosts.is_empty() {
                global.unset("keepalive.hosts")?;
            } else {
                let encoded = serde_json::to_string(&hosts).map_err(state::failure)?;
                global.set("keepalive.hosts", &encoded)?;
            }
            global.save()?;
        }

        if ctx.paths.db.try_exists()? {
            let store = daemon::open_db_for_write(&ctx.paths)?;
            if let Some(mut record) = store
                .get_install(host, &agent_home)
                .map_err(state::failure)?
            {
                let mut manifest = state::metadata(&record)?;
                manifest.proxy = false;
                if !manifest.adapter
                    && !manifest.skill
                    && manifest.instructions_repos.is_empty()
                    && manifest.service.is_none()
                {
                    store
                        .delete_install(host, &agent_home)
                        .map_err(state::failure)?;
                } else {
                    state::set_metadata(&mut record, &manifest)?;
                    store.upsert_install(&record).map_err(state::failure)?;
                }
            }
        }
    }

    writeln!(
        ctx.stdout,
        "ok {} proxy disabled{}",
        host.as_str(),
        if dry_run { " (dry-run)" } else { "" }
    )?;
    Ok(ExitCode::SUCCESS)
}

fn status(ctx: &mut Ctx<'_>, json: bool) -> Result<ExitCode, CliError> {
    let config = ctx.load_config()?;
    let feature_enabled = config.get_bool("features.cache_keepalive") == Some(true);
    let hosts = config
        .get_list("keepalive.hosts")
        .map_or_else(Vec::new, <[String]>::to_vec);
    let port = config.get_int("proxy.port").unwrap_or(7879);
    let daemon_running = matches!(daemon::probe(&ctx.paths), DaemonState::Running { .. });

    let (totals, sessions): (KeepaliveTotals, Vec<KeepaliveSessionRecord>) =
        if ctx.paths.db.try_exists()? {
            let conn = daemon::open_db(&ctx.paths)?;
            let store =
                tkm_store::Store::from_read_only_connection(conn).map_err(state::failure)?;
            let totals = store.keepalive_totals().map_err(state::failure)?;
            let sessions = store.list_keepalive_sessions().map_err(state::failure)?;
            (totals, sessions)
        } else {
            (KeepaliveTotals::default(), Vec::new())
        };

    if json {
        let payload = ProxyStatusJson {
            feature_enabled,
            hosts,
            port,
            daemon_running,
            totals: KeepaliveTotalsJson {
                pings: totals.pings,
                gross_cost_usd: totals.gross_cost_usd,
                unknown_cost_pings: totals.unknown_cost_pings,
                realized_saving_usd: totals.realized_saving_usd,
                net_saving_usd: totals.net_saving_usd,
            },
            sessions: sessions
                .into_iter()
                .map(|s| SessionJson {
                    session_key: s.session_key,
                    host: s.host,
                    login_kind: s.login_kind,
                    status: s.status,
                    reason: s.reason,
                    ttl_seconds: s.ttl_seconds,
                    pings: s.pings,
                    last_seen_at: s.last_seen_at,
                    last_ping_at: s.last_ping_at,
                })
                .collect(),
        };
        writeln!(
            ctx.stdout,
            "{}",
            serde_json::to_string_pretty(&payload).map_err(state::failure)?
        )?;
        return Ok(ExitCode::SUCCESS);
    }

    writeln!(
        ctx.stdout,
        "Proxy: http://127.0.0.1:{port} (tkmd: {})",
        if daemon_running { "running" } else { "down" }
    )?;
    writeln!(
        ctx.stdout,
        "features.cache_keepalive: {}",
        if feature_enabled { "on" } else { "off" }
    )?;
    writeln!(
        ctx.stdout,
        "keepalive.hosts: {}",
        if hosts.is_empty() {
            "(none)".to_owned()
        } else {
            hosts.join(", ")
        }
    )?;
    writeln!(
        ctx.stdout,
        "Keep-alive totals: {} pings, ${:.4} gross cost, ${:.4} realized savings, ${:.4} net",
        totals.pings, totals.gross_cost_usd, totals.realized_saving_usd, totals.net_saving_usd
    )?;
    if sessions.is_empty() {
        writeln!(ctx.stdout, "Sessions: (none)")?;
    } else {
        writeln!(ctx.stdout, "Sessions:")?;
        for s in sessions {
            let reason = s
                .reason
                .as_deref()
                .map_or_else(String::new, |r| format!(" ({r})"));
            writeln!(
                ctx.stdout,
                "  {} [{}] login={} status={} pings={}{}",
                s.session_key, s.host, s.login_kind, s.status, s.pings, reason
            )?;
        }
    }
    Ok(ExitCode::SUCCESS)
}
