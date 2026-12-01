#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::pedantic)]

use std::path::PathBuf;
use tkm_config::config::{ConfigError, ConfigFile, Layer, LoadInputs, Value, load};
use tkm_config::features;

fn test_inputs(dir: &std::path::Path, repo: Option<PathBuf>) -> LoadInputs {
    LoadInputs {
        global_path: dir.join("config.toml"),
        repo_root: repo,
        env: Vec::new(),
        flags: Vec::new(),
    }
}

#[test]
fn registry_has_expected_existing_and_new_features() {
    assert!(!features::all().is_empty());
    for name in [
        "fact_injection",
        "facts",
        "loop_guard",
        "prune",
        "decisions",
        "session_folding",
        "ledger",
        "host_claude",
        "host_codex",
        "host_agy",
        "host_cursor",
        "host_kimi",
        "host_deepseek",
        "host_opencode",
        "host_pi",
    ] {
        let feat = features::find(name).unwrap_or_else(|| panic!("missing feature {name}"));
        assert!(feat.default, "{name} should default to true");
        assert_eq!(feat.config_key, format!("features.{name}"));
    }

    for name in [
        "context_budget",
        "model_routing",
        "cache_keepalive",
        "fact_extraction_model",
    ] {
        let feat = features::find(name).unwrap_or_else(|| panic!("missing feature {name}"));
        assert!(!feat.default, "{name} should default to false");
        assert_eq!(feat.config_key, format!("features.{name}"));
    }

    for restricted in [
        "decisions",
        "model_routing",
        "cache_keepalive",
        "fact_extraction_model",
    ] {
        let feat = features::find(restricted).unwrap();
        assert!(
            !feat.repo_can_enable,
            "{restricted} must not allow repo layers to turn it ON"
        );
    }
}

#[test]
fn registered_features_roundtrip_via_config_file_and_load() {
    let dir = tempfile::tempdir().unwrap();
    let global = dir.path().join("config.toml");

    let mut file = ConfigFile::load(global.clone(), Layer::Global).unwrap();
    file.set("features.fact_injection", "false").unwrap();
    file.set("features.context_budget", "true").unwrap();
    file.save().unwrap();

    let cfg = load(&test_inputs(dir.path(), None)).unwrap();
    assert_eq!(cfg.get_bool("features.fact_injection"), Some(false));
    assert_eq!(cfg.source("features.fact_injection"), Some(Layer::Global));
    assert_eq!(cfg.get_bool("features.context_budget"), Some(true));
    assert_eq!(cfg.source("features.context_budget"), Some(Layer::Global));
    assert_eq!(cfg.get_bool("features.facts"), Some(true));
    assert_eq!(cfg.source("features.facts"), Some(Layer::Default));

    let mut file = ConfigFile::load(global, Layer::Global).unwrap();
    assert_eq!(
        file.get("features.fact_injection")
            .as_deref()
            .map(str::trim),
        Some("false")
    );
    file.unset("features.fact_injection").unwrap();
    file.save().unwrap();

    let cfg = load(&test_inputs(dir.path(), None)).unwrap();
    assert_eq!(cfg.get_bool("features.fact_injection"), Some(true));
    assert_eq!(cfg.source("features.fact_injection"), Some(Layer::Default));
}

#[test]
fn feature_layer_precedence() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();

    let mut global = ConfigFile::load(dir.path().join("config.toml"), Layer::Global).unwrap();
    global.set("features.fact_injection", "false").unwrap();
    global.save().unwrap();

    let cfg = load(&test_inputs(dir.path(), Some(repo.clone()))).unwrap();
    assert_eq!(cfg.get_bool("features.fact_injection"), Some(false));
    assert_eq!(cfg.source("features.fact_injection"), Some(Layer::Global));

    let mut repo_file = ConfigFile::load(repo.join(".tokenimum.toml"), Layer::Repo).unwrap();
    repo_file.set("features.fact_injection", "true").unwrap();
    repo_file.save().unwrap();

    let cfg = load(&test_inputs(dir.path(), Some(repo.clone()))).unwrap();
    assert_eq!(cfg.get_bool("features.fact_injection"), Some(true));
    assert_eq!(cfg.source("features.fact_injection"), Some(Layer::Repo));

    let mut local_file =
        ConfigFile::load(repo.join(".tokenimum.local.toml"), Layer::RepoLocal).unwrap();
    local_file.set("features.fact_injection", "false").unwrap();
    local_file.save().unwrap();

    let cfg = load(&test_inputs(dir.path(), Some(repo.clone()))).unwrap();
    assert_eq!(cfg.get_bool("features.fact_injection"), Some(false));
    assert_eq!(
        cfg.source("features.fact_injection"),
        Some(Layer::RepoLocal)
    );

    let mut inputs = test_inputs(dir.path(), Some(repo.clone()));
    inputs.env = vec![("TKM_FEATURES_FACT_INJECTION".into(), "true".into())];
    let cfg = load(&inputs).unwrap();
    assert_eq!(cfg.get_bool("features.fact_injection"), Some(true));
    assert_eq!(cfg.source("features.fact_injection"), Some(Layer::Env));

    inputs.flags = vec!["features.fact_injection=false".into()];
    let cfg = load(&inputs).unwrap();
    assert_eq!(cfg.get_bool("features.fact_injection"), Some(false));
    assert_eq!(cfg.source("features.fact_injection"), Some(Layer::Flags));
}

#[test]
fn restricted_features_cannot_be_enabled_by_repo_layers_but_can_be_disabled() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();

    for key in [
        "features.decisions",
        "features.model_routing",
        "features.cache_keepalive",
    ] {
        let mut repo_file = ConfigFile::load(repo.join(".tokenimum.toml"), Layer::Repo).unwrap();
        let err = repo_file.set(key, "true").unwrap_err();
        assert!(
            matches!(err, ConfigError::RestrictedInRepo { .. }),
            "expected RestrictedInRepo for {key}, got {err:?}"
        );

        let mut local_file =
            ConfigFile::load(repo.join(".tokenimum.local.toml"), Layer::RepoLocal).unwrap();
        let err = local_file.set(key, "true").unwrap_err();
        assert!(
            matches!(err, ConfigError::RestrictedInRepo { .. }),
            "expected RestrictedInRepo in local for {key}, got {err:?}"
        );
    }

    // Repo layers CAN turn restricted features OFF.
    let mut repo_file = ConfigFile::load(repo.join(".tokenimum.toml"), Layer::Repo).unwrap();
    repo_file.set("features.decisions", "false").unwrap();
    repo_file.save().unwrap();

    // Hand-edited repo file trying to turn ON model_routing is ignored during load.
    std::fs::write(
        repo.join(".tokenimum.local.toml"),
        "[features]\nmodel_routing = true\n",
    )
    .unwrap();

    let cfg = load(&test_inputs(dir.path(), Some(repo))).unwrap();
    assert_eq!(cfg.get("features.decisions"), Some(&Value::Bool(false)));
    assert_eq!(cfg.source("features.decisions"), Some(Layer::Repo));
    assert_eq!(cfg.get_bool("features.model_routing"), Some(false));
    assert!(
        cfg.ignored
            .iter()
            .any(|ig| ig.key == "features.model_routing" && ig.layer == Layer::RepoLocal),
        "expected ignored entry for features.model_routing: {:?}",
        cfg.ignored
    );
}
