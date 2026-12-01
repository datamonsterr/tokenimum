#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::pedantic)]

mod support_ops;
use support_ops::Sandbox;

#[test]
fn features_list_shows_all_features_and_json_flag_works() {
    let s = Sandbox::new();
    let out = s.run(&["features", "list"]);
    assert!(out.status.success(), "{out:?}");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("fact_injection"), "{stdout}");
    assert!(stdout.contains("context_budget"), "{stdout}");
    assert!(stdout.contains("decisions"), "{stdout}");

    let json_out = s.run(&["features", "list", "--json"]);
    assert!(json_out.status.success(), "{json_out:?}");
    let rows: Vec<serde_json::Value> = serde_json::from_slice(&json_out.stdout).unwrap();
    let fi = rows
        .iter()
        .find(|row| row["name"] == "fact_injection")
        .expect("fact_injection in json");
    assert_eq!(fi["enabled"], true);
    assert_eq!(fi["default"], true);
    assert_eq!(fi["source"], "Default");
    assert!(fi["description"].as_str().is_some_and(|d| !d.is_empty()));

    let cb = rows
        .iter()
        .find(|row| row["name"] == "context_budget")
        .expect("context_budget in json");
    assert_eq!(cb["enabled"], false);
    assert_eq!(cb["default"], false);
    assert_eq!(cb["source"], "Default");
}

#[test]
fn features_on_and_off_update_global_repo_and_local_config() {
    let s = Sandbox::new();
    assert!(
        s.run(&["features", "off", "fact_injection"])
            .status
            .success()
    );
    let rows: Vec<serde_json::Value> =
        serde_json::from_slice(&s.run(&["features", "list", "--json"]).stdout).unwrap();
    let fi = rows.iter().find(|r| r["name"] == "fact_injection").unwrap();
    assert_eq!(fi["enabled"], false);
    assert_eq!(fi["source"], "Global");

    assert!(
        s.run(&["features", "on", "fact_injection", "--repo"])
            .status
            .success()
    );
    let rows: Vec<serde_json::Value> =
        serde_json::from_slice(&s.run(&["features", "list", "--json"]).stdout).unwrap();
    let fi = rows.iter().find(|r| r["name"] == "fact_injection").unwrap();
    assert_eq!(fi["enabled"], true);
    assert_eq!(fi["source"], "Repo");

    assert!(
        s.run(&["features", "off", "fact_injection", "--local"])
            .status
            .success()
    );
    let rows: Vec<serde_json::Value> =
        serde_json::from_slice(&s.run(&["features", "list", "--json"]).stdout).unwrap();
    let fi = rows.iter().find(|r| r["name"] == "fact_injection").unwrap();
    assert_eq!(fi["enabled"], false);
    assert_eq!(fi["source"], "RepoLocal");
}

#[test]
fn features_restricted_cannot_be_enabled_in_repo_or_local() {
    let s = Sandbox::new();
    let on_repo = s.run(&["features", "on", "decisions", "--repo"]);
    assert!(!on_repo.status.success());

    let off_repo = s.run(&["features", "off", "decisions", "--repo"]);
    assert!(off_repo.status.success(), "{off_repo:?}");
}

#[test]
fn features_unknown_name_exits_nonzero_and_lists_valid_names() {
    let s = Sandbox::new();
    let out = s.run(&["features", "on", "not_a_real_feature"]);
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("not_a_real_feature"), "{stderr}");
    assert!(stderr.contains("fact_injection"), "{stderr}");
}
