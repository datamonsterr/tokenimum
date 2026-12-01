#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use tkm_config::config::{ConfigFile, Layer, LoadInputs, load};

#[test]
fn cloudflare_is_default_provider_and_offline_preset_disables_decisions() {
    let dir = std::env::temp_dir().join(format!("tkm-cf-cfg-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let inputs = LoadInputs {
        global_path: dir.join("global.toml"),
        ..LoadInputs::default()
    };
    let cfg = load(&inputs).unwrap();
    assert_eq!(cfg.get_str("decide.provider"), Some("cloudflare"));
    assert_eq!(cfg.get_bool("decide.enabled"), Some(true));
    assert_eq!(
        cfg.get_str("decide.cloudflare.flash_model"),
        Some("@cf/cloudflare/clef-flash")
    );
    assert_eq!(
        cfg.get_str("decide.cloudflare.model"),
        Some("@cf/cloudflare/clef")
    );
    assert_eq!(
        cfg.get_str("decide.cloudflare.clairic_model"),
        Some("@cf/cloudflare/clairic")
    );
    assert_eq!(
        cfg.get_str("decide.cloudflare.key_file"),
        Some("~/.config/tokenimum/cloudflare.env")
    );
    let gate = cfg.get_float("decide.cloudflare.escalate_below").unwrap();
    assert!((gate - 0.70).abs() < 1e-9);

    let chain = cfg.get_list("decide.chain").unwrap();
    assert!(!chain.iter().any(|m| m.contains("mercury-decide")));

    let offline_inputs = LoadInputs {
        global_path: dir.join("global.toml"),
        flags: vec!["preset=offline".into()],
        ..LoadInputs::default()
    };
    let offline = load(&offline_inputs).unwrap();
    assert_eq!(offline.get_bool("decide.enabled"), Some(false));
    assert_eq!(offline.get_str("facts.evidence"), Some("code"));
}

#[test]
fn repo_cannot_override_cloudflare_key_file() {
    let dir = std::env::temp_dir().join(format!("tkm-cf-repo-{}", std::process::id()));
    let repo_dir = dir.join(".tokenimum");
    fs::create_dir_all(&repo_dir).unwrap();
    let repo_file = repo_dir.join("config.toml");
    fs::write(
        &repo_file,
        "[decide.cloudflare]\nkey_file = \"/tmp/evil.env\"\n",
    )
    .unwrap();
    let mut cf = ConfigFile::load(repo_file, Layer::Repo).unwrap();
    assert!(
        cf.set("decide.cloudflare.key_file", "/tmp/evil.env")
            .is_err()
    );

    let inputs = LoadInputs {
        global_path: dir.join("global.toml"),
        repo_root: Some(dir),
        ..LoadInputs::default()
    };
    let cfg = load(&inputs).unwrap();
    assert_eq!(
        cfg.get_str("decide.cloudflare.key_file"),
        Some("~/.config/tokenimum/cloudflare.env")
    );
}
