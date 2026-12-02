#![forbid(unsafe_code)]
#![cfg(target_os = "linux")] // These real-binary fixtures assert Linux XDG path semantics.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::pedantic)]

mod support_init;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use support_init::{Fixture, stdout};

#[test]
fn doctor_reports_daemon_down_and_missing_hooks() {
    let fixture = Fixture::new();
    fixture.init();
    fs::write(
        fixture.home.join(".claude/settings.json"),
        "{\"hooks\":{}}\n",
    )
    .unwrap();
    let output = fixture.run(&["doctor"]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let report = stdout(&output);
    assert!(report.contains("fail daemon:"), "{report}");
    assert!(report.contains("fail claude hooks:"), "{report}");
    for check in [
        "socket:",
        "database:",
        "claude version:",
        "claude events:",
        "opencode shim:",
        "key:",
    ] {
        assert!(report.contains(check), "{report}");
    }
    assert!(
        report.lines().all(|line| ["ok ", "warn ", "fail "]
            .iter()
            .any(|prefix| line.starts_with(prefix))),
        "{report}"
    );
}

#[test]
fn doctor_probe_offline() {
    let fixture = Fixture::new();
    let output = fixture.run(&["doctor", "--probe"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stdout(&output).contains("model probes: skipped (offline)"),
        "{output:?}"
    );
    assert!(!fixture.paths.db.exists());
}

#[test]
fn doctor_detects_edited_shim() {
    let fixture = Fixture::new();
    fixture.init();
    let path = fixture.home.join(".pi/agent/extensions/tokenimum.ts");
    let content = fs::read_to_string(&path).unwrap() + "// edited\n";
    fs::write(path, content).unwrap();
    let output = fixture.run(&["doctor"]);
    assert!(stdout(&output).contains("fail pi shim:"), "{output:?}");
}

#[test]
fn doctor_key_contents_are_never_printed() {
    let fixture = Fixture::new();
    let path = tkm_decide::key::default_key_file(&fixture.home);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, "OPENROUTER_API_KEY=fixture-secret-never-display\n").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    let output = fixture.run(&["doctor"]);
    let report = stdout(&output);
    assert!(report.contains("ok key:"), "{report}");
    assert!(!report.contains("fixture-secret-never-display"));
    assert!(!String::from_utf8_lossy(&output.stderr).contains("fixture-secret-never-display"));
}

#[test]
fn doctor_reports_healthy_with_fake_monitor_and_installed_hooks() {
    use std::io::Write;
    use std::os::unix::net::UnixListener;
    use tkm_proto::monitor::{MONITOR_MAX_FRAME, MONITOR_SOCKET_NAME, MonitorMessage};
    let fixture = Fixture::new();
    fixture.init();
    fs::create_dir_all(fixture.paths.socket.parent().unwrap()).unwrap();
    let listener =
        UnixListener::bind(fixture.paths.socket.with_file_name(MONITOR_SOCKET_NAME)).unwrap();
    let peer = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let frame = tkm_proto::encode_frame(
            &MonitorMessage::Hello {
                version: tkm_proto::PROTOCOL_VERSION,
                daemon_version: None,
                started_at_ms: None,
            },
            MONITOR_MAX_FRAME,
        )
        .unwrap();
        stream.write_all(&frame).unwrap();
    });
    let output = fixture.run(&["doctor"]);
    peer.join().unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(!stdout(&output).contains("fail "), "{output:?}");
}

#[test]
fn doctor_bounds_harness_version_and_warns_on_timeout() {
    let fixture = Fixture::new();
    fixture.init();
    fixture.script("claude", "while :; do :; done\n");
    let started = std::time::Instant::now();
    let output = fixture.run(&["doctor"]);
    assert!(started.elapsed() < std::time::Duration::from_secs(10));
    let text = stdout(&output);
    assert!(
        text.contains("warn claude version: tkm: --version timed out after 5 s"),
        "{output:?}"
    );
    assert!(!text.contains("fail claude version"), "{output:?}");
}

#[test]
fn doctor_accepts_a_slow_harness_version() {
    let fixture = Fixture::new();
    fixture.init();
    fixture.script("claude", "/bin/sleep 2\necho 'claude 9.9.9'\n");
    let output = fixture.run(&["doctor"]);
    assert!(
        stdout(&output).contains("ok claude version: claude 9.9.9"),
        "{output:?}"
    );
}

#[test]
fn doctor_persists_fallback_then_clears_it_after_repair() {
    use tkm_hosts::{HostAdapter, InstallContext};
    use tkm_proto::Host;
    let fixture = Fixture::new();
    fixture.init();
    fs::write(
        fixture.home.join(".claude/settings.json"),
        "{\"hooks\":{}}\n",
    )
    .unwrap();
    fixture.run(&["doctor"]);
    let store = tkm_store::Store::open(&fixture.paths.db).unwrap();
    assert!(store.host_fold_only(Host::Claude).unwrap());
    let plan = stdout(&fixture.run(&["init", "--dry-run", "--only", "claude"]));
    // Missing hooks caused the fallback, so init must plan to install them (no doctor/init loop).
    assert!(plan.contains("claude: hooks"), "{plan}");
    tkm_hosts::claude::ClaudeAdapter
        .install(&InstallContext {
            agent_home: fixture.home.join(".claude"),
            repo_root: None,
            dry_run: false,
        })
        .unwrap();
    fixture.run(&["doctor"]);
    assert!(!store.host_fold_only(Host::Claude).unwrap());
}

#[test]
fn doctor_warns_when_the_unit_is_inactive_but_a_daemon_runs() {
    let fixture = Fixture::new();
    fixture.init();
    fixture.script("systemctl", "case \"$*\" in *is-active*) exit 3;; esac\n");
    let _daemon = fixture.paths.lock_daemon().unwrap().expect("lock is free");
    let report = stdout(&fixture.run(&["doctor"]));
    let line = report
        .lines()
        .find(|line| line.starts_with("warn service:"))
        .unwrap_or_else(|| panic!("{report}"));
    assert!(line.contains("tkmd.service is not active"), "{line}");
    assert!(line.contains("unmanaged"), "{line}");
}

#[test]
fn doctor_is_quiet_when_the_unit_is_active() {
    let fixture = Fixture::new();
    fixture.init();
    let _daemon = fixture.paths.lock_daemon().unwrap().expect("lock is free");
    let report = stdout(&fixture.run(&["doctor"]));
    assert!(!report.contains("warn service:"), "{report}");
}

const WRAPPED: [(&str, &str, &str); 3] = [
    (
        ".claude/settings.json",
        include_str!("../../tkm-hosts/tests/fixtures/wrapped_claude_settings.json"),
        "claude",
    ),
    (
        ".codex/hooks.json",
        include_str!("../../tkm-hosts/tests/fixtures/wrapped_codex_hooks.json"),
        "codex",
    ),
    (
        ".gemini/config/hooks.json",
        include_str!("../../tkm-hosts/tests/fixtures/wrapped_agy_hooks.json"),
        "agy",
    ),
];

fn wrap(fixture: &Fixture) {
    for (relative, contents, _) in WRAPPED {
        fs::write(fixture.home.join(relative), contents).unwrap();
    }
}

fn hook_files(fixture: &Fixture) -> Vec<String> {
    WRAPPED
        .iter()
        .map(|(relative, _, _)| fs::read_to_string(fixture.home.join(relative)).unwrap())
        .collect()
}

#[test]
fn doctor_is_healthy_with_wrapped_hook_entries() {
    use tkm_proto::Host;
    let fixture = Fixture::new();
    fixture.init();
    wrap(&fixture);
    let report = stdout(&fixture.run(&["doctor"]));
    for (_, _, host) in WRAPPED {
        assert!(
            report.contains(&format!("ok {host} hooks: present")),
            "{report}"
        );
    }
    assert!(!report.contains("fail claude hooks"), "{report}");
    let store = tkm_store::Store::open(&fixture.paths.db).unwrap();
    for host in [Host::Claude, Host::Codex, Host::Agy] {
        assert!(!store.host_fold_only(host).unwrap(), "{host:?}");
    }
}

#[test]
fn init_is_idempotent_with_wrapped_hook_entries() {
    let fixture = Fixture::new();
    fixture.init();
    wrap(&fixture);
    let before = hook_files(&fixture);
    for _ in 0..2 {
        let output = fixture.run(&["init", "--yes", "--only", "claude,codex,agy"]);
        assert!(output.status.success(), "{output:?}");
        assert_eq!(hook_files(&fixture), before);
    }
}

#[test]
fn stored_fallback_from_missing_hooks_does_not_block_install() {
    use tkm_proto::Host;
    let fixture = Fixture::new();
    fixture.init();
    fs::write(
        fixture.home.join(".claude/settings.json"),
        "{\"hooks\":{}}\n",
    )
    .unwrap();
    fixture.run(&["doctor"]);
    let store = tkm_store::Store::open(&fixture.paths.db).unwrap();
    assert!(store.host_fold_only(Host::Claude).unwrap());
    let output = fixture.run(&["init", "--yes", "--only", "claude"]);
    assert!(output.status.success(), "{output:?}");
    let text = fs::read_to_string(fixture.home.join(".claude/settings.json")).unwrap();
    assert!(text.contains("tkm-hook"), "{text}");
    fixture.run(&["doctor"]);
    assert!(!store.host_fold_only(Host::Claude).unwrap());
}

fn skill_file(fixture: &Fixture) -> std::path::PathBuf {
    fixture.home.join(".claude/skills/tokenimum/SKILL.md")
}

fn claude_fold_only(fixture: &Fixture) -> bool {
    tkm_store::Store::open(&fixture.paths.db)
        .unwrap()
        .host_fold_only(tkm_proto::Host::Claude)
        .unwrap()
}

fn restamp(fixture: &Fixture, version: &str) {
    let path = skill_file(fixture);
    let text = fs::read_to_string(&path).unwrap();
    let current = format!("version={} ", env!("CARGO_PKG_VERSION"));
    assert!(text.contains(&current), "{text}");
    fs::write(path, text.replace(&current, &format!("version={version} "))).unwrap();
}

#[test]
fn doctor_accepts_a_skill_that_differs_only_in_version() {
    let fixture = Fixture::new();
    fixture.init();
    restamp(&fixture, "0.0.1");
    let report = stdout(&fixture.run(&["doctor"]));
    assert!(report.contains("ok claude skill:"), "{report}");
    assert!(!report.contains("fail claude skill"), "{report}");
    assert!(!claude_fold_only(&fixture));
}

#[test]
fn doctor_warns_on_a_changed_skill_body_without_a_fallback() {
    let fixture = Fixture::new();
    fixture.init();
    let path = skill_file(&fixture);
    let text = fs::read_to_string(&path).unwrap() + "- `tkm old`: removed command.\n";
    fs::write(path, text).unwrap();
    let output = fixture.run(&["doctor"]);
    let report = stdout(&output);
    assert!(
        report.contains("warn claude skill: outdated; run tkm init"),
        "{report}"
    );
    assert!(!claude_fold_only(&fixture));
}

#[test]
fn doctor_keeps_hook_health_when_the_skill_is_missing() {
    let fixture = Fixture::new();
    fixture.init();
    fs::remove_file(skill_file(&fixture)).unwrap();
    let report = stdout(&fixture.run(&["doctor"]));
    assert!(report.contains("fail claude skill:"), "{report}");
    assert!(report.contains("ok claude hooks:"), "{report}");
    assert!(!claude_fold_only(&fixture));
}
