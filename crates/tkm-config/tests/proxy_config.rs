#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::pedantic)]

use tkm_config::config::{LoadInputs, Value, load};

#[test]
fn proxy_and_keepalive_defaults_and_repo_restrictions() {
    let dir = tempfile::tempdir().unwrap();
    let global = dir.path().join("config.toml");
    let repo = dir.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    // Untrusted repo tries to enable keepalive.hosts
    std::fs::write(
        repo.join(".tokenimum.toml"),
        "[keepalive]\nhosts = [\"claude\"]\n",
    )
    .unwrap();

    let effective = load(&LoadInputs {
        global_path: global,
        repo_root: Some(repo),
        env: Vec::new(),
        flags: Vec::new(),
    })
    .unwrap();

    assert_eq!(effective.get_int("proxy.port"), Some(7879));
    assert_eq!(
        effective.get_str("proxy.anthropic.upstream"),
        Some("https://api.anthropic.com")
    );
    assert_eq!(effective.get_list("keepalive.hosts"), Some(&[][..]));
    assert_eq!(effective.get_str("keepalive.idle_limit"), Some("3h"));
    assert_eq!(effective.get_str("keepalive.margin"), Some("30s"));
    assert_eq!(effective.get_float("keepalive.max_spend_ratio"), Some(0.5));
    assert!(
        effective.ignored.iter().any(|i| i.key == "keepalive.hosts"),
        "keepalive.hosts must be restricted in repo config: {:?}",
        effective.ignored
    );

    // Global config can set all of them.
    let global2 = dir.path().join("config2.toml");
    std::fs::write(
        &global2,
        r#"
[proxy]
port = 8899

[proxy.anthropic]
upstream = "http://127.0.0.1:9999"

[keepalive]
hosts = ["claude"]
idle_limit = "90m"
margin = "45s"
"#,
    )
    .unwrap();
    let effective2 = load(&LoadInputs {
        global_path: global2,
        repo_root: None,
        env: Vec::new(),
        flags: Vec::new(),
    })
    .unwrap();
    assert_eq!(effective2.get_int("proxy.port"), Some(8899));
    assert_eq!(
        effective2.get_str("proxy.anthropic.upstream"),
        Some("http://127.0.0.1:9999")
    );
    assert_eq!(
        effective2.get("keepalive.hosts"),
        Some(&Value::List(vec!["claude".to_owned()]))
    );
    assert_eq!(effective2.get_str("keepalive.idle_limit"), Some("90m"));
    assert_eq!(effective2.get_str("keepalive.margin"), Some("45s"));
}
