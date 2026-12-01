#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use tkm_config::config::{ConfigFile, EffectiveConfig, Layer};

#[test]
fn cloudflare_is_default_provider_and_offline_preset_disables_decisions() {
    let cfg = EffectiveConfig::load(&[], Some("default"), None, None);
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

    let offline = EffectiveConfig::load(&[], Some("offline"), None, None);
    assert_eq!(offline.get_bool("decide.enabled"), Some(false));
    assert_eq!(offline.get_str("facts.evidence"), Some("code"));
}

#[test]
fn repo_cannot_override_cloudflare_key_file() {
    let mut repo_toml =
        ConfigFile::parse("[decide.cloudflare]\nkey_file = \"/tmp/evil.env\"\n").unwrap();
    assert!(
        repo_toml
            .set("decide.cloudflare.key_file", "/tmp/evil.env")
            .is_err()
    );
    let cfg = EffectiveConfig::load(&[(Layer::Repo, repo_toml)], None, None, None);
    assert_eq!(
        cfg.get_str("decide.cloudflare.key_file"),
        Some("~/.config/tokenimum/cloudflare.env")
    );
}
