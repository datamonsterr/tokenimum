#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::pedantic)]

use std::fs;
use std::path::PathBuf;
use std::process::ExitCode;

use tempfile::TempDir;
use tkm_cli::{
    cli::{
        ConfigLayerArgs, FeaturesArgs, FeaturesCommand, FeaturesToggleArgs, InitArgs, UninstallArgs,
    },
    cmd::{features, init, uninstall},
    ctx::Ctx,
};
use tkm_config::{paths::Paths, repo::repo_identity};
use tkm_proto::Host;

fn run_ctx(dir: &TempDir, home: &std::path::Path) -> (Paths, Vec<(String, String)>, PathBuf) {
    let paths = Paths::from_dirs(
        home,
        Some(&dir.path().join("data")),
        Some(&dir.path().join("config")),
        Some(&dir.path().join("run")),
    );
    let repo = dir.path().join("repo");
    fs::create_dir_all(&repo).unwrap();
    let env = vec![
        ("HOME".into(), home.to_string_lossy().into_owned()),
        ("PATH".into(), String::new()),
        (
            "XDG_DATA_HOME".into(),
            dir.path().join("data").to_string_lossy().into_owned(),
        ),
        (
            "XDG_CONFIG_HOME".into(),
            dir.path().join("config").to_string_lossy().into_owned(),
        ),
    ];
    (paths, env, repo)
}

#[test]
fn codex_auto_compact_write_restore_roundtrip_via_manifest() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let codex_home = home.join(".codex");
    fs::create_dir_all(&codex_home).unwrap();
    let config_toml = codex_home.join("config.toml");
    let initial =
        "# user settings\nmodel = \"gpt-5-codex\"\nmodel_auto_compact_token_limit = 220000\n";
    fs::write(&config_toml, initial).unwrap();

    let (paths, env, repo) = run_ctx(&dir, &home);
    let repo_id = repo_identity(&repo, "", Some(&home));
    let mut out = Vec::new();
    let mut err = Vec::new();
    let mut ctx = Ctx {
        paths,
        cwd: repo,
        repo: repo_id,
        env,
        stdout: &mut out,
        stderr: &mut err,
    };

    // Feature off: init must leave Codex config.toml untouched.
    let code = init::run(
        &mut ctx,
        &InitArgs {
            yes: true,
            dry_run: false,
            home: Some(codex_home),
            host: Some(Host::Codex),
            only: vec![],
            superorchestrator: false,
            no_shims: false,
            preset: None,
        },
    )
    .unwrap();
    assert_eq!(code, ExitCode::SUCCESS);
    assert_eq!(
        fs::read_to_string(&config_toml).unwrap(),
        initial,
        "feature off must not touch codex config.toml"
    );

    // Turning context_budget on sets model_auto_compact_token_limit to threshold_tokens.
    features::run(
        &mut ctx,
        &FeaturesArgs {
            command: FeaturesCommand::On(FeaturesToggleArgs {
                name: "context_budget".into(),
                layer: ConfigLayerArgs {
                    global: true,
                    repo: false,
                    local: false,
                },
            }),
        },
    )
    .unwrap();
    let after_on = fs::read_to_string(&config_toml).unwrap();
    assert!(
        after_on.contains("model_auto_compact_token_limit = 100000"),
        "{after_on}"
    );
    assert!(after_on.contains("# user settings"), "{after_on}");

    // Turning context_budget off restores the previous value.
    features::run(
        &mut ctx,
        &FeaturesArgs {
            command: FeaturesCommand::Off(FeaturesToggleArgs {
                name: "context_budget".into(),
                layer: ConfigLayerArgs {
                    global: true,
                    repo: false,
                    local: false,
                },
            }),
        },
    )
    .unwrap();
    let after_off = fs::read_to_string(&config_toml).unwrap();
    assert!(
        after_off.contains("model_auto_compact_token_limit = 220000"),
        "{after_off}"
    );

    // Turn on again and then uninstall -> restores previous value.
    features::run(
        &mut ctx,
        &FeaturesArgs {
            command: FeaturesCommand::On(FeaturesToggleArgs {
                name: "context_budget".into(),
                layer: ConfigLayerArgs {
                    global: true,
                    repo: false,
                    local: false,
                },
            }),
        },
    )
    .unwrap();
    assert!(
        fs::read_to_string(&config_toml)
            .unwrap()
            .contains("model_auto_compact_token_limit = 100000")
    );

    let code = uninstall::run(
        &mut ctx,
        &UninstallArgs {
            dry_run: false,
            host: Some(Host::Codex),
        },
    )
    .unwrap();
    assert_eq!(code, ExitCode::SUCCESS);
    let after_uninstall = fs::read_to_string(&config_toml).unwrap();
    assert!(
        after_uninstall.contains("model_auto_compact_token_limit = 220000"),
        "{after_uninstall}"
    );
}
