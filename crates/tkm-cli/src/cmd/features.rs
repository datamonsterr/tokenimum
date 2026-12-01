//! Feature toggle inspection and editing (`tkm features`).

use std::process::ExitCode;

use serde::Serialize;
use tkm_config::{
    config::{ConfigFile, Layer},
    features::{self, Feature},
};

use crate::{
    cli::{FeaturesArgs, FeaturesCommand},
    cmd::config::target,
    ctx::Ctx,
    error::CliError,
};

#[derive(Serialize)]
struct FeatureListEntry {
    name: &'static str,
    enabled: bool,
    source: &'static str,
    default: bool,
    description: &'static str,
}

fn layer_name(layer: Layer) -> &'static str {
    match layer {
        Layer::Default => "Default",
        Layer::Preset => "Preset",
        Layer::Global => "Global",
        Layer::Repo => "Repo",
        Layer::RepoLocal => "RepoLocal",
        Layer::Env => "Env",
        Layer::Flags => "Flags",
    }
}

fn resolve_feature(name: &str) -> Result<&'static Feature, CliError> {
    features::find(name).ok_or_else(|| {
        CliError::Usage(format!(
            "unknown feature: {name} (valid features: {})",
            features::names().join(", ")
        ))
    })
}

/// Execute `tkm features` subcommands.
///
/// # Errors
/// Returns an error for unknown features, restricted repository toggles, or I/O failures.
pub fn run(ctx: &mut Ctx<'_>, args: &FeaturesArgs) -> Result<ExitCode, CliError> {
    match &args.command {
        FeaturesCommand::List(list_args) => {
            let config = ctx.load_config()?;
            let entries: Vec<FeatureListEntry> = features::all()
                .iter()
                .map(|feature| FeatureListEntry {
                    name: feature.name,
                    enabled: config
                        .get_bool(feature.config_key)
                        .unwrap_or(feature.default),
                    source: layer_name(config.source(feature.config_key).unwrap_or(Layer::Default)),
                    default: feature.default,
                    description: feature.description,
                })
                .collect();
            if list_args.json {
                let json = serde_json::to_string_pretty(&entries)
                    .map_err(|err| CliError::Usage(err.to_string()))?;
                writeln!(ctx.stdout, "{json}")?;
            } else {
                for entry in &entries {
                    let state = if entry.enabled { "on" } else { "off" };
                    let default = if entry.default { "on" } else { "off" };
                    writeln!(
                        ctx.stdout,
                        "{:<18} {:<4} {:<10} (default: {:<3}) {}",
                        entry.name, state, entry.source, default, entry.description
                    )?;
                }
            }
        }
        FeaturesCommand::On(toggle_args) => {
            let feature = resolve_feature(&toggle_args.name)?;
            let (path, layer) = target(ctx, &toggle_args.layer)?;
            let mut file = ConfigFile::load(path, layer)?;
            file.set(feature.config_key, "true")?;
            file.save()?;
            if feature.name == "context_budget" {
                super::init::sync_context_budget_hosts(ctx)?;
            }
        }
        FeaturesCommand::Off(toggle_args) => {
            let feature = resolve_feature(&toggle_args.name)?;
            let (path, layer) = target(ctx, &toggle_args.layer)?;
            let mut file = ConfigFile::load(path, layer)?;
            file.set(feature.config_key, "false")?;
            file.save()?;
            if feature.name == "context_budget" {
                super::init::sync_context_budget_hosts(ctx)?;
            }
        }
    }
    Ok(ExitCode::SUCCESS)
}
