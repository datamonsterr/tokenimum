//! Wrapper-installed tokenimum hooks (`agent-hook tokenimum --host H --event E`) are recognised.
#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used)]
use serde_json::json;
use std::{fs, path::PathBuf};
use tkm_hosts::{
    HostAdapter, InstallContext, agy::AgyAdapter, claude::ClaudeAdapter, codex::CodexAdapter,
    writer,
};

const CLAUDE: &str = include_str!("fixtures/wrapped_claude_settings.json");
const CODEX: &str = include_str!("fixtures/wrapped_codex_hooks.json");
const AGY: &str = include_str!("fixtures/wrapped_agy_hooks.json");

struct Home(tempfile::TempDir);
impl Home {
    fn with(relative: &str, contents: Option<&str>) -> (Self, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(relative);
        if let Some(contents) = contents {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, contents).unwrap();
        }
        (Self(dir), path)
    }
    fn context(&self, dry_run: bool) -> InstallContext {
        InstallContext {
            agent_home: self.0.path().to_path_buf(),
            repo_root: None,
            dry_run,
        }
    }
}

fn assert_untouched(adapter: &dyn HostAdapter, relative: &str, fixture: &str) {
    let (home, path) = Home::with(relative, Some(fixture));
    let dry = adapter.install(&home.context(true)).unwrap();
    assert!(dry.changed_files.is_empty(), "doctor would flag: {dry:?}");
    for _ in 0..2 {
        let report = adapter.install(&home.context(false)).unwrap();
        assert!(report.changed_files.is_empty(), "{report:?}");
        assert_eq!(fs::read_to_string(&path).unwrap(), fixture);
    }
}

#[test]
fn wrapped_claude_entries_are_left_alone() {
    assert_untouched(&ClaudeAdapter::new(), "settings.json", CLAUDE);
}

#[test]
fn wrapped_codex_entries_are_left_alone() {
    assert_untouched(&CodexAdapter::new(), "hooks.json", CODEX);
}

#[test]
fn wrapped_agy_entries_are_left_alone() {
    assert_untouched(&AgyAdapter::new(), "config/hooks.json", AGY);
}

#[test]
fn empty_homes_get_plain_entries() {
    for (adapter, relative) in [
        (&ClaudeAdapter::new() as &dyn HostAdapter, "settings.json"),
        (&CodexAdapter::new(), "hooks.json"),
        (&AgyAdapter::new(), "config/hooks.json"),
    ] {
        let (home, path) = Home::with(relative, None);
        adapter.install(&home.context(false)).unwrap();
        let text = fs::read_to_string(path).unwrap();
        assert!(text.contains("tkm-hook"), "{text}");
        assert!(!text.contains("agent-hook"), "{text}");
    }
}

#[test]
fn partially_wrapped_claude_adds_only_the_missing_events() {
    let partial = json!({"hooks": {"Stop": [{"hooks": [{"type":"command",
        "command":"/x/agent-hook tokenimum --host claude --event turn_end"}]}]}});
    let (home, path) = Home::with("settings.json", Some(&partial.to_string()));
    ClaudeAdapter::new().install(&home.context(false)).unwrap();
    let value: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap();
    assert_eq!(value["hooks"]["Stop"].as_array().unwrap().len(), 1);
    assert_eq!(value["hooks"]["Stop"][0], partial["hooks"]["Stop"][0]);
    assert_eq!(value["hooks"]["SessionStart"].as_array().unwrap().len(), 1);
}

#[test]
fn unrelated_hooks_mentioning_tokenimum_are_not_ours() {
    let foreign = json!({"hooks": {"Stop": [{"hooks": [
        {"type":"command","command":"/usr/bin/notify --note tokenimum --host claude --event turn_end"},
        {"type":"command","command":"/x/agent-hook rtk --host claude --event turn_end"},
        {"type":"command","command":"/x/agent-hook tokenimum --host codex --event turn_end"},
        {"type":"command","command":"/x/agent-hook tokenimum --host claude"},
        {"type":"command","command":"echo tokenimum"}
    ]}]}});
    let (home, path) = Home::with("settings.json", Some(&foreign.to_string()));
    ClaudeAdapter::new().install(&home.context(false)).unwrap();
    let value: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap();
    assert_eq!(value["hooks"]["Stop"][0], foreign["hooks"]["Stop"][0]);
    assert_eq!(value["hooks"]["Stop"].as_array().unwrap().len(), 2);
}

#[test]
fn ownership_rule_accepts_plain_and_wrapped_forms_only() {
    let own = |command: &str| writer::owns_handler(&json!({"command": command}), "claude");
    assert!(own("tkm-hook --host claude --event prompt"));
    assert!(own("/opt/bin/tkm-hook --host claude --event prompt"));
    assert!(own("/x/agent-hook tokenimum --host claude --event prompt"));
    assert!(!own("/x/agent-hook tokenimum --host codex --event prompt"));
    assert!(!own("/x/agent-hook tokenimum --host claude"));
    assert!(!own("/x/agent-hook rtk --host claude --event prompt"));
    assert!(!own(
        "/x/other --label tokenimum --host claude --event prompt"
    ));
    let exec = json!({"command":"/x/agent-hook","args":["tokenimum","--host","claude","--event","prompt"]});
    assert!(writer::owns_handler(&exec, "claude"));
}

#[test]
fn uninstall_never_removes_wrapped_entries() {
    for (adapter, relative, fixture) in [
        (
            &ClaudeAdapter::new() as &dyn HostAdapter,
            "settings.json",
            CLAUDE,
        ),
        (&CodexAdapter::new(), "hooks.json", CODEX),
        (&AgyAdapter::new(), "config/hooks.json", AGY),
    ] {
        let (home, path) = Home::with(relative, Some(fixture));
        let dry = adapter.uninstall(&home.context(true)).unwrap();
        assert!(dry.changed_files.is_empty(), "{dry:?}");
        assert!(
            dry.instructions
                .iter()
                .any(|line| line.contains("wrapped hooks left in place")),
            "{dry:?}"
        );
        let report = adapter.uninstall(&home.context(false)).unwrap();
        assert!(report.changed_files.is_empty(), "{report:?}");
        assert_eq!(fs::read_to_string(&path).unwrap(), fixture);
    }
}

#[test]
fn uninstall_removes_plain_entries_but_keeps_wrapped_ones() {
    let mixed = json!({"hooks": {
        "Stop": [
            {"hooks": [{"type":"command","command":"/x/agent-hook tokenimum --host claude --event turn_end"}]},
            {"hooks": [{"type":"command","command":"tkm-hook","args":["--host","claude","--event","turn_end"]}]}
        ],
        "SessionEnd": [
            {"hooks": [{"type":"command","command":"tkm-hook","args":["--host","claude","--event","session_end"]}]}
        ]
    }});
    let (home, path) = Home::with("settings.json", Some(&mixed.to_string()));
    let report = ClaudeAdapter::new().uninstall(&home.context(true)).unwrap();
    assert_eq!(report.changed_files, vec![path.clone()]);
    ClaudeAdapter::new()
        .uninstall(&home.context(false))
        .unwrap();
    let value: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(value["hooks"]["Stop"].as_array().unwrap().len(), 1);
    assert_eq!(value["hooks"]["Stop"][0], mixed["hooks"]["Stop"][0]);
    assert!(value["hooks"].get("SessionEnd").is_none());
}
