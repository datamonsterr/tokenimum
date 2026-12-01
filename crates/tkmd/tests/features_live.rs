#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::pedantic)]

mod common;

use std::sync::Arc;

use common::*;
use tkm_proto::EventKind;
use tkmd::daemon::DaemonOptions;
use tkmd::decider::NullDecider;
use tkmd::settings::FileSettings;

#[tokio::test]
async fn daemon_honors_fact_injection_toggle_written_mid_session() {
    let env = Env::new();
    seed_fact(&env, "example.com");

    let mut options = DaemonOptions::new(env.paths.clone());
    options.settings = Arc::new(FileSettings::new(env.paths.clone(), Vec::new()));
    options.decider = Arc::new(NullDecider);
    let daemon = tkmd::daemon::Daemon::new(options);

    let start = daemon.handle(session_start()).await;
    assert_eq!(start.stdout, "");

    let first_prompt = daemon.handle(prompt()).await;
    let first_text = additional_context(&first_prompt).expect("first prompt injects fact1");
    assert!(first_text.contains("example.com"), "{first_text}");

    // Toggle fact_injection OFF mid-session via the global config file.
    std::fs::create_dir_all(env.paths.global_config.parent().unwrap()).unwrap();
    std::fs::write(
        &env.paths.global_config,
        "[features]\nfact_injection = false\n",
    )
    .unwrap();
    seed_fact(&env, "second-fact.org");

    let second_prompt = daemon.handle(prompt()).await;
    assert_eq!(
        additional_context(&second_prompt),
        None,
        "mid-session disable must suppress next prompt injection"
    );

    // Toggle fact_injection back ON mid-session.
    std::fs::write(
        &env.paths.global_config,
        "[features]\nfact_injection = true\n",
    )
    .unwrap();

    let third_prompt = daemon.handle(prompt()).await;
    let third_text =
        additional_context(&third_prompt).expect("re-enabling mid-session injects new fact");
    assert!(third_text.contains("second-fact.org"), "{third_text}");
}

#[tokio::test]
async fn daemon_honors_session_folding_toggle_written_mid_session() {
    let env = Env::new();
    let mut options = DaemonOptions::new(env.paths.clone());
    options.settings = Arc::new(FileSettings::new(env.paths.clone(), Vec::new()));
    options.decider = Arc::new(NullDecider);
    let daemon = tkmd::daemon::Daemon::new(options);

    daemon.handle(session_start()).await;
    daemon.handle(prompt()).await;

    std::fs::create_dir_all(env.paths.global_config.parent().unwrap()).unwrap();
    std::fs::write(
        &env.paths.global_config,
        "[features]\nsession_folding = false\n",
    )
    .unwrap();

    let end_req = request(EventKind::SessionEnd, fixture("SessionEnd"));
    daemon.handle(end_req).await;
    daemon.settle().await;
    daemon.flush_now().await;

    let store = env.store();
    let repo = tkm_core::model::RepoKey(FIXTURE_REPO.into());
    let sessions = store.list_sessions_by_repo(&repo, 10).unwrap();
    assert!(!sessions.is_empty());
    assert_ne!(
        sessions[0].fold_status, "folded",
        "session_folding = false must skip folding"
    );
}
