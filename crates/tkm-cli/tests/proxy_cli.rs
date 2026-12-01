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

    // Enable proxy for claude
    let enable_out = s.run(&["proxy", "enable", "claude"]);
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
    let reenable_out = s.run(&["proxy", "enable", "claude"]);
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
