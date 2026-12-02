#![forbid(unsafe_code)]
#![cfg(target_os = "linux")] // These real-binary fixtures assert Linux XDG path semantics.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::pedantic)]
//! A half-started daemon (hook socket up, monitor socket not yet bound) must not fail
//! `tkm init` or `tkm doctor` (issue #63).

mod support_init;

use std::io::Write;
use std::os::unix::net::UnixListener;
use std::time::{Duration, Instant};
use support_init::{Fixture, stdout};
use tkm_proto::monitor::{MONITOR_MAX_FRAME, MONITOR_SOCKET_NAME, MonitorMessage};

fn bind_main(fixture: &Fixture) -> UnixListener {
    std::fs::create_dir_all(fixture.paths.socket.parent().unwrap()).unwrap();
    UnixListener::bind(&fixture.paths.socket).unwrap()
}

/// Binds the monitor socket after `delay` and answers every subscriber with Hello.
fn monitor_after(fixture: &Fixture, delay: Duration) {
    let path = fixture.paths.socket.with_file_name(MONITOR_SOCKET_NAME);
    std::thread::spawn(move || {
        std::thread::sleep(delay);
        let listener = UnixListener::bind(path).unwrap();
        while let Ok((mut stream, _)) = listener.accept() {
            let frame = tkm_proto::encode_frame(
                &MonitorMessage::Hello {
                    version: tkm_proto::PROTOCOL_VERSION,
                    daemon_version: None,
                    started_at_ms: None,
                },
                MONITOR_MAX_FRAME,
            )
            .unwrap();
            let _ = stream.write_all(&frame);
        }
    });
}

fn detached_fixture(daemon_lifetime_secs: u32) -> Fixture {
    let fixture = Fixture::new();
    std::fs::remove_file(fixture.bin.join("systemctl")).unwrap();
    std::fs::remove_file(fixture.bin.join("launchctl")).unwrap();
    fixture.script("tkmd", &format!("exec /bin/sleep {daemon_lifetime_secs}\n"));
    fixture
}

#[test]
fn init_waits_for_the_monitor_socket() {
    let fixture = detached_fixture(6);
    let _main = bind_main(&fixture);
    monitor_after(&fixture, Duration::from_millis(1500));
    let started = Instant::now();
    let output = fixture.run(&["init", "--yes", "--only", "claude"]);
    assert!(output.status.success(), "{output:?}");
    assert!(
        started.elapsed() >= Duration::from_millis(1400),
        "{output:?}"
    );
    let report = stdout(&output);
    assert!(!report.contains("fail daemon"), "{report}");
    assert!(
        !String::from_utf8_lossy(&output.stderr).contains("not ready"),
        "{output:?}"
    );
}

#[test]
fn init_warns_but_succeeds_when_the_daemon_never_becomes_ready() {
    let fixture = detached_fixture(9);
    let _main = bind_main(&fixture);
    let output = fixture.run(&["init", "--yes", "--only", "claude"]);
    assert!(output.status.success(), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("warn daemon: not ready after 5 s"),
        "{output:?}"
    );
}

#[test]
fn doctor_tolerates_a_monitor_socket_that_appears_late() {
    let fixture = Fixture::new();
    let _main = bind_main(&fixture);
    monitor_after(&fixture, Duration::from_millis(1000));
    let output = fixture.run(&["doctor"]);
    let report = stdout(&output);
    assert!(report.contains("ok daemon:"), "{report}");
    assert!(!report.contains("fail daemon"), "{report}");
}

#[test]
fn doctor_reports_a_monitor_socket_that_stays_missing() {
    let fixture = Fixture::new();
    let _main = bind_main(&fixture);
    let started = Instant::now();
    let output = fixture.run(&["doctor"]);
    assert!(
        started.elapsed() >= Duration::from_millis(1900),
        "{output:?}"
    );
    assert!(
        stdout(&output).contains("fail daemon: monitor socket missing after 2s"),
        "{output:?}"
    );
}
