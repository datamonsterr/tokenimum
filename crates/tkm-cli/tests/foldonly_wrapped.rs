#![forbid(unsafe_code)]
#![cfg(target_os = "linux")] // These real-binary fixtures assert Linux XDG path semantics.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::pedantic)]

mod support_init;
use std::fs;
use support_init::{Fixture, stdout};
use tkm_proto::Host;

const WRAPPED: [(&str, &str, &str, Host); 3] = [
    (
        ".claude/settings.json",
        include_str!("../../tkm-hosts/tests/fixtures/wrapped_claude_settings.json"),
        "claude",
        Host::Claude,
    ),
    (
        ".codex/hooks.json",
        include_str!("../../tkm-hosts/tests/fixtures/wrapped_codex_hooks.json"),
        "codex",
        Host::Codex,
    ),
    (
        ".gemini/config/hooks.json",
        include_str!("../../tkm-hosts/tests/fixtures/wrapped_agy_hooks.json"),
        "agy",
        Host::Agy,
    ),
];

fn wrap(fixture: &Fixture) {
    for (relative, contents, _, _) in WRAPPED {
        fs::write(fixture.home.join(relative), contents).unwrap();
    }
}

fn hook_files(fixture: &Fixture) -> Vec<String> {
    WRAPPED
        .iter()
        .map(|(relative, ..)| fs::read_to_string(fixture.home.join(relative)).unwrap())
        .collect()
}

fn fall_back(fixture: &Fixture) {
    let store = tkm_store::Store::open(&fixture.paths.db).unwrap();
    for (.., host) in WRAPPED {
        store.record_host_health(host, false).unwrap();
    }
}

const ONLY: [&str; 4] = ["init", "--yes", "--only", "claude,codex,agy"];

#[test]
fn fold_only_init_keeps_wrapped_entries_byte_identical() {
    let fixture = Fixture::new();
    fixture.init();
    wrap(&fixture);
    let before = hook_files(&fixture);
    fall_back(&fixture);
    let output = fixture.run(&ONLY);
    assert!(output.status.success(), "{output:?}");
    assert_eq!(hook_files(&fixture), before);
    let report = stdout(&output);
    for (_, _, host, _) in WRAPPED {
        assert!(
            report.contains(&format!("{host}: wrapped hooks left in place")),
            "{report}"
        );
    }
}

#[test]
fn dry_run_that_lists_no_hook_file_writes_none() {
    let fixture = Fixture::new();
    fixture.init();
    wrap(&fixture);
    let before = hook_files(&fixture);
    fall_back(&fixture);
    let dry = stdout(&fixture.run(&["init", "--dry-run", "--only", "claude,codex,agy"]));
    for (relative, ..) in WRAPPED {
        assert!(!dry.contains(relative), "{dry}");
    }
    fixture.run(&ONLY);
    assert_eq!(hook_files(&fixture), before);
}

#[test]
fn fold_only_init_removes_stale_plain_entries_and_dry_run_lists_them() {
    let fixture = Fixture::new();
    fixture.init();
    fall_back(&fixture);
    let before = hook_files(&fixture);
    assert!(before.iter().all(|text| text.contains("tkm-hook")));
    let dry = stdout(&fixture.run(&["init", "--dry-run", "--only", "claude,codex,agy"]));
    for (relative, ..) in WRAPPED {
        assert!(
            dry.contains(relative),
            "{relative} missing from dry run:\n{dry}"
        );
    }
    assert_eq!(hook_files(&fixture), before, "dry run wrote files");
    let output = fixture.run(&ONLY);
    assert!(output.status.success(), "{output:?}");
    for text in hook_files(&fixture) {
        assert!(!text.contains("tkm-hook"), "{text}");
    }
}

#[test]
fn uninstall_leaves_wrapped_entries() {
    let fixture = Fixture::new();
    fixture.init();
    wrap(&fixture);
    let before = hook_files(&fixture);
    let output = fixture.run(&["uninstall"]);
    assert!(output.status.success(), "{output:?}");
    assert_eq!(hook_files(&fixture), before);
}

#[test]
fn doctor_clears_fallback_when_wrapped_hooks_are_present() {
    let fixture = Fixture::new();
    fixture.init();
    wrap(&fixture);
    fall_back(&fixture);
    let report = stdout(&fixture.run(&["doctor"]));
    for (_, _, host, _) in WRAPPED {
        assert!(
            report.contains(&format!(
                "ok {host} hooks: present (cleared fold-only fallback)"
            )),
            "{report}"
        );
    }
    let store = tkm_store::Store::open(&fixture.paths.db).unwrap();
    for (.., host) in WRAPPED {
        assert!(!store.host_fold_only(host).unwrap());
    }
}

#[test]
fn doctor_warns_when_record_is_fold_only_but_hooks_are_present() {
    let fixture = Fixture::new();
    fixture.init();
    fall_back(&fixture);
    // Fold-only init removes plain hooks and records fold-only; the owner then wraps hooks.
    fixture.run(&ONLY);
    wrap(&fixture);
    fall_back(&fixture);
    let output = fixture.run(&["doctor"]);
    let report = stdout(&output);
    for (_, _, host, _) in WRAPPED {
        assert!(
            report.contains(&format!("warn {host} hooks: present")),
            "{report}"
        );
        assert!(!report.contains(&format!("fail {host} hooks")), "{report}");
    }
    assert!(
        report.contains("run tkm init to switch to hooks"),
        "{report}"
    );
    let store = tkm_store::Store::open(&fixture.paths.db).unwrap();
    for (.., host) in WRAPPED {
        assert!(!store.host_fold_only(host).unwrap());
    }
}
