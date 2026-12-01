#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::pedantic)]

use tkm_config::config::{LoadInputs, Value, load};

#[test]
fn routing_defaults_and_repo_restrictions() {
    let dir = tempfile::tempdir().unwrap();
    let global = dir.path().join("config.toml");
    let repo = dir.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();

    // Untrusted repo tries to enable model_routing, routing.hosts, and routing.pairs
    std::fs::write(
        repo.join(".tokenimum.toml"),
        r#"
[features]
model_routing = true

[routing]
hosts = ["claude"]
pairs = ["claude:claude-opus-5-5=claude-haiku-5-5"]
"#,
    )
    .unwrap();

    let effective = load(&LoadInputs {
        global_path: global,
        repo_root: Some(repo),
        env: Vec::new(),
        flags: Vec::new(),
    })
    .unwrap();

    assert_eq!(effective.get_bool("features.model_routing"), Some(false));
    assert_eq!(effective.get_list("routing.hosts"), Some(&[][..]));
    assert_eq!(
        effective.get_list("routing.pairs"),
        Some(&["claude:claude-opus-5-5=claude-sonnet-5-5".to_owned()][..])
    );
    assert_eq!(effective.get_float("routing.min_confidence"), Some(0.85));
    assert_eq!(effective.get_int("routing.timeout_ms"), Some(300));
    let always_strong = effective.get_list("routing.always_strong").unwrap();
    for expected in [
        "orchestrator",
        "conductor",
        "pr-reviewer",
        "planner",
        "reviewer",
        "plan_mode",
        "first_turn",
    ] {
        assert!(
            always_strong.iter().any(|item| item == expected),
            "missing default always_strong role {expected} in {always_strong:?}"
        );
    }

    assert!(
        effective
            .ignored
            .iter()
            .any(|i| i.key == "features.model_routing"),
        "features.model_routing must be restricted in repo config: {:?}",
        effective.ignored
    );
    assert!(
        effective.ignored.iter().any(|i| i.key == "routing.hosts"),
        "routing.hosts must be restricted in repo config: {:?}",
        effective.ignored
    );

    // Global config can set all routing options.
    let global2 = dir.path().join("config2.toml");
    std::fs::write(
        &global2,
        r#"
[features]
model_routing = true

[routing]
hosts = ["claude"]
pairs = ["claude:claude-opus-5-5=claude-sonnet-5-5"]
min_confidence = 0.9
timeout_ms = 250
always_strong = ["orchestrator", "first_turn"]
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

    assert_eq!(effective2.get_bool("features.model_routing"), Some(true));
    assert_eq!(
        effective2.get("routing.hosts"),
        Some(&Value::List(vec!["claude".to_owned()]))
    );
    assert_eq!(effective2.get_float("routing.min_confidence"), Some(0.9));
    assert_eq!(effective2.get_int("routing.timeout_ms"), Some(250));
    assert_eq!(
        effective2.get("routing.always_strong"),
        Some(&Value::List(vec![
            "orchestrator".to_owned(),
            "first_turn".to_owned(),
        ]))
    );
}
