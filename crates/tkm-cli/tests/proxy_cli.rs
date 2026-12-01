#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::pedantic)]

mod support_ops;
use support_ops::Sandbox;

#[test]
fn proxy_enable_disable_and_uninstall_round_trip() {
    let s = Sandbox::new();
    let claude_home = s.home.path().join(".claude");
    std::fs::create_dir_all(&claude_home).unwrap();
    let settings_path = claude_home.join("settings.json");
    std::fs::write(
        &settings_path,
        r#"{
  "theme": "dark",
  "env": {
    "CUSTOM_VAR": "keep-me"
  }
}
"#,
    )
    .unwrap();

    // Enable proxy for claude (with ANTHROPIC_API_KEY in env)
    let enable_out = s.run_with_env(
        &["proxy", "enable", "claude"],
        &[("ANTHROPIC_API_KEY", "sk-ant-test")],
    );
    assert!(enable_out.status.success(), "{enable_out:?}");
    let stdout = String::from_utf8_lossy(&enable_out.stdout);
    let stderr = String::from_utf8_lossy(&enable_out.stderr);
    let combined = format!("{stdout}\n{stderr}");
    assert!(
        combined.to_lowercase().contains("tkmd"),
        "must warn that harness depends on tkmd running: {combined}"
    );

    let settings: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&settings_path).unwrap()).unwrap();
    assert_eq!(settings["theme"], "dark");
    assert_eq!(settings["env"]["CUSTOM_VAR"], "keep-me");
    assert_eq!(
        settings["env"]["ANTHROPIC_BASE_URL"],
        "http://127.0.0.1:7879"
    );

    // proxy status works and shows keepalive.hosts
    let status_out = s.run(&["proxy", "status"]);
    assert!(status_out.status.success(), "{status_out:?}");
    let status_text = String::from_utf8_lossy(&status_out.stdout);
    assert!(status_text.contains("claude"), "{status_text}");

    // Disable proxy for claude
    let disable_out = s.run(&["proxy", "disable", "claude"]);
    assert!(disable_out.status.success(), "{disable_out:?}");
    let settings_after_disable: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&settings_path).unwrap()).unwrap();
    assert_eq!(settings_after_disable["theme"], "dark");
    assert_eq!(settings_after_disable["env"]["CUSTOM_VAR"], "keep-me");
    assert!(
        settings_after_disable["env"]
            .get("ANTHROPIC_BASE_URL")
            .is_none()
    );

    // Re-enable and then run `tkm uninstall` to verify manifest reversal
    let reenable_out = s.run_with_env(
        &["proxy", "enable", "claude"],
        &[("ANTHROPIC_API_KEY", "sk-ant-test")],
    );
    assert!(reenable_out.status.success(), "{reenable_out:?}");
    let uninstall_out = s.run(&["uninstall", "--host", "claude"]);
    assert!(uninstall_out.status.success(), "{uninstall_out:?}");
    let settings_after_uninstall: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&settings_path).unwrap()).unwrap();
    assert_eq!(settings_after_uninstall["theme"], "dark");
    assert_eq!(settings_after_uninstall["env"]["CUSTOM_VAR"], "keep-me");
    assert!(
        settings_after_uninstall["env"]
            .get("ANTHROPIC_BASE_URL")
            .is_none()
    );
}

#[test]
fn proxy_enable_refuses_without_api_key_and_allows_each_api_key_form() {
    let s = Sandbox::new();
    let claude_home = s.home.path().join(".claude");
    std::fs::create_dir_all(&claude_home).unwrap();
    let settings_path = claude_home.join("settings.json");
    let original = r#"{"theme": "dark"}"#;
    std::fs::write(&settings_path, original).unwrap();

    // 1. No API key in env or settings.json -> refused (non-zero), cites ADR 0054, file untouched
    let refused = s.run(&["proxy", "enable", "claude"]);
    assert!(!refused.status.success(), "{refused:?}");
    let err = String::from_utf8_lossy(&refused.stderr);
    assert!(err.contains("ADR 0054"), "{err}");
    assert_eq!(std::fs::read_to_string(&settings_path).unwrap(), original);

    // 2. ANTHROPIC_API_KEY in settings.json env -> allowed
    std::fs::write(
        &settings_path,
        r#"{"env": {"ANTHROPIC_API_KEY": "sk-ant-settings"}}"#,
    )
    .unwrap();
    let ok_settings_env = s.run(&["proxy", "enable", "claude"]);
    assert!(ok_settings_env.status.success(), "{ok_settings_env:?}");
    assert!(s.run(&["proxy", "disable", "claude"]).status.success());

    // 3. apiKeyHelper in settings.json -> allowed
    std::fs::write(
        &settings_path,
        r#"{"apiKeyHelper": "/bin/echo sk-ant-helper"}"#,
    )
    .unwrap();
    let ok_helper = s.run(&["proxy", "enable", "claude"]);
    assert!(ok_helper.status.success(), "{ok_helper:?}");
    assert!(s.run(&["proxy", "disable", "claude"]).status.success());

    // 4. ANTHROPIC_API_KEY in process env -> allowed
    std::fs::write(&settings_path, original).unwrap();
    let ok_env = s.run_with_env(
        &["proxy", "enable", "claude"],
        &[("ANTHROPIC_API_KEY", "sk-ant-env")],
    );
    assert!(ok_env.status.success(), "{ok_env:?}");
}
