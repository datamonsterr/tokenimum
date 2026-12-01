#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::pedantic)]

mod common;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use common::*;
use serde_json::{Value, json};
use tkm_proto::{EventKind, Host, PROTOCOL_VERSION, Request, monitor::SessionUpdate};
use tkmd::daemon::DaemonOptions;
use tkmd::decider::NullDecider;
use tkmd::settings::FileSettings;

fn write_claude_transcript(path: &std::path::Path, entries: &[(u64, u64, u64, &str)]) {
    let mut lines = Vec::new();
    for (idx, (input, cache_read, cache_write, prompt)) in entries.iter().enumerate() {
        lines.push(
            json!({
                "type": "user",
                "timestamp": format!("2026-12-01T00:0{}:00Z", idx),
                "message": { "role": "user", "content": prompt }
            })
            .to_string(),
        );
        lines.push(
            json!({
                "type": "assistant",
                "timestamp": format!("2026-12-01T00:0{}:05Z", idx),
                "message": {
                    "id": format!("msg_{idx}"),
                    "model": "claude-sonnet-4-5",
                    "content": [{ "type": "text", "text": "ok" }],
                    "usage": {
                        "input_tokens": input,
                        "cache_read_input_tokens": cache_read,
                        "cache_creation_input_tokens": cache_write,
                        "output_tokens": 50
                    }
                }
            })
            .to_string(),
        );
    }
    std::fs::write(path, lines.join("\n") + "\n").unwrap();
}

fn write_codex_rollout(path: &std::path::Path, entries: &[(u64, u64, u64, &str)]) {
    let mut lines = Vec::new();
    lines.push(
        json!({
            "timestamp": "2026-12-01T00:00:00Z",
            "type": "session_meta",
            "payload": {
                "id": "codex-sess-1",
                "cwd": "/tmp",
                "originator": "codex_cli_rs"
            }
        })
        .to_string(),
    );
    let mut cum_input = 0_u64;
    for (idx, (input, cached, cache_write, prompt)) in entries.iter().enumerate() {
        let total_input = input + cached + cache_write;
        cum_input += total_input;
        lines.push(
            json!({
                "timestamp": format!("2026-12-01T00:0{}:00Z", idx),
                "type": "event_msg",
                "payload": {
                    "type": "task_started",
                    "turn_id": format!("turn-{idx}")
                }
            })
            .to_string(),
        );
        lines.push(
            json!({
                "timestamp": format!("2026-12-01T00:0{}:01Z", idx),
                "type": "event_msg",
                "payload": {
                    "type": "user_message",
                    "message": prompt
                }
            })
            .to_string(),
        );
        lines.push(
            json!({
                "timestamp": format!("2026-12-01T00:0{}:02Z", idx),
                "type": "event_msg",
                "payload": {
                    "type": "token_count",
                    "info": {
                        "last_token_usage": {
                            "input_tokens": total_input,
                            "cached_input_tokens": cached,
                            "cache_write_input_tokens": cache_write,
                            "output_tokens": 50
                        },
                        "total_token_usage": {
                            "input_tokens": cum_input,
                            "cached_input_tokens": cached,
                            "cache_write_input_tokens": cache_write,
                            "output_tokens": 50
                        }
                    }
                }
            })
            .to_string(),
        );
        lines.push(
            json!({
                "timestamp": format!("2026-12-01T00:0{}:03Z", idx),
                "type": "event_msg",
                "payload": {
                    "type": "task_complete",
                    "turn_id": format!("turn-{idx}")
                }
            })
            .to_string(),
        );
    }
    std::fs::write(path, lines.join("\n") + "\n").unwrap();
}

fn repo_dir(env: &Env) -> PathBuf {
    let dir = env.dir.path().join("repo");
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn claude_req(
    env: &Env,
    kind: EventKind,
    native: &str,
    transcript: &std::path::Path,
    extra: Value,
) -> Request {
    let repo = repo_dir(env);
    let mut payload = json!({
        "session_id": "sess-cb-1",
        "transcript_path": transcript,
        "cwd": repo,
        "hook_event_name": native,
    });
    if let (Some(obj), Some(ext)) = (payload.as_object_mut(), extra.as_object()) {
        for (k, v) in ext {
            obj.insert(k.clone(), v.clone());
        }
    }
    Request {
        version: PROTOCOL_VERSION,
        host: Host::Claude,
        event: kind,
        host_event: Some(native.into()),
        payload,
        env: BTreeMap::new(),
        cwd: Some(repo.to_string_lossy().into_owned()),
    }
}

fn codex_req(
    env: &Env,
    kind: EventKind,
    native: &str,
    transcript: &std::path::Path,
    extra: Value,
) -> Request {
    let repo = repo_dir(env);
    let mut payload = json!({
        "session_id": "codex-sess-1",
        "transcript_path": transcript,
        "cwd": repo,
        "hook_event_name": native,
        "model": "gpt-5-codex",
    });
    if let (Some(obj), Some(ext)) = (payload.as_object_mut(), extra.as_object()) {
        for (k, v) in ext {
            obj.insert(k.clone(), v.clone());
        }
    }
    Request {
        version: PROTOCOL_VERSION,
        host: Host::Codex,
        event: kind,
        host_event: Some(native.into()),
        payload,
        env: BTreeMap::new(),
        cwd: Some(repo.to_string_lossy().into_owned()),
    }
}

fn state_files_in(data_dir: &std::path::Path) -> Vec<PathBuf> {
    let dir = data_dir.join("context-state");
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    entries.filter_map(Result::ok).map(|e| e.path()).collect()
}

fn daemon_with_file_settings(env: &Env) -> Arc<tkmd::daemon::Daemon> {
    let mut options = DaemonOptions::new(env.paths.clone());
    options.settings = Arc::new(FileSettings::new(env.paths.clone(), Vec::new()));
    options.decider = Arc::new(NullDecider);
    tkmd::daemon::Daemon::new(options)
}

#[tokio::test]
async fn feature_off_does_nothing() {
    let env = Env::new();
    let transcript = env.dir.path().join("claude.jsonl");
    write_claude_transcript(&transcript, &[(50_000, 60_000, 10_000, "big prompt")]);

    let daemon = daemon_with_file_settings(&env);
    daemon
        .handle(claude_req(
            &env,
            EventKind::SessionStart,
            "SessionStart",
            &transcript,
            json!({"source": "startup"}),
        ))
        .await;
    daemon
        .handle(claude_req(
            &env,
            EventKind::Prompt,
            "UserPromptSubmit",
            &transcript,
            json!({"prompt": "big prompt"}),
        ))
        .await;
    daemon
        .handle(claude_req(
            &env,
            EventKind::TurnEnd,
            "Stop",
            &transcript,
            json!({}),
        ))
        .await;
    daemon.settle().await;
    let next = daemon
        .handle(claude_req(
            &env,
            EventKind::Prompt,
            "UserPromptSubmit",
            &transcript,
            json!({"prompt": "next"}),
        ))
        .await;
    daemon.flush_now().await;

    assert_eq!(additional_context(&next), None);
    assert!(state_files_in(&env.paths.data_dir).is_empty());
}

#[tokio::test]
async fn crossing_detection_and_hysteresis_with_claude_log() {
    let env = Env::new();
    std::fs::create_dir_all(env.paths.global_config.parent().unwrap()).unwrap();
    std::fs::write(
        &env.paths.global_config,
        "[features]\ncontext_budget = true\n[context_budget]\nthreshold_tokens = 100000\nhysteresis_tokens = 20000\n",
    )
    .unwrap();

    let transcript = env.dir.path().join("claude.jsonl");
    write_claude_transcript(&transcript, &[(30_000, 30_000, 0, "turn 1")]);

    let daemon = daemon_with_file_settings(&env);
    daemon
        .handle(claude_req(
            &env,
            EventKind::SessionStart,
            "SessionStart",
            &transcript,
            json!({"source": "startup"}),
        ))
        .await;
    daemon
        .handle(claude_req(
            &env,
            EventKind::Prompt,
            "UserPromptSubmit",
            &transcript,
            json!({"prompt": "turn 1"}),
        ))
        .await;
    daemon
        .handle(claude_req(
            &env,
            EventKind::TurnEnd,
            "Stop",
            &transcript,
            json!({}),
        ))
        .await;
    daemon.settle().await;
    assert!(
        state_files_in(&env.paths.data_dir).is_empty(),
        "below threshold"
    );

    // Crosses 100k (50k + 45k + 10k = 105k).
    write_claude_transcript(
        &transcript,
        &[
            (30_000, 30_000, 0, "turn 1"),
            (50_000, 45_000, 10_000, "turn 2"),
        ],
    );
    daemon
        .handle(claude_req(
            &env,
            EventKind::Prompt,
            "UserPromptSubmit",
            &transcript,
            json!({"prompt": "turn 2"}),
        ))
        .await;
    daemon
        .handle(claude_req(
            &env,
            EventKind::TurnEnd,
            "Stop",
            &transcript,
            json!({}),
        ))
        .await;
    daemon.settle().await;

    let steer = daemon
        .handle(claude_req(
            &env,
            EventKind::Prompt,
            "UserPromptSubmit",
            &transcript,
            json!({"prompt": "turn 3"}),
        ))
        .await;
    let steer_text = additional_context(&steer).expect("steering message injected");
    assert!(steer_text.contains("/compact"), "{steer_text}");
    assert!(steer_text.contains("context-state"), "{steer_text}");

    let files = state_files_in(&env.paths.data_dir);
    assert!(
        files
            .iter()
            .any(|p| p.extension().is_some_and(|e| e == "md"))
    );
    assert!(
        files
            .iter()
            .any(|p| p.extension().is_some_and(|e| e == "json"))
    );

    // Still above 100k -> hysteresis prevents nagging.
    daemon
        .handle(claude_req(
            &env,
            EventKind::TurnEnd,
            "Stop",
            &transcript,
            json!({}),
        ))
        .await;
    daemon.settle().await;
    let no_nag = daemon
        .handle(claude_req(
            &env,
            EventKind::Prompt,
            "UserPromptSubmit",
            &transcript,
            json!({"prompt": "turn 4"}),
        ))
        .await;
    assert_eq!(additional_context(&no_nag), None, "must not nag every turn");

    // Drop to 90k (above 80k re-arm point) -> still not re-armed.
    write_claude_transcript(&transcript, &[(40_000, 50_000, 0, "turn 4")]);
    daemon
        .handle(claude_req(
            &env,
            EventKind::TurnEnd,
            "Stop",
            &transcript,
            json!({}),
        ))
        .await;
    daemon.settle().await;
    write_claude_transcript(&transcript, &[(50_000, 55_000, 0, "turn 5")]);
    daemon
        .handle(claude_req(
            &env,
            EventKind::Prompt,
            "UserPromptSubmit",
            &transcript,
            json!({"prompt": "turn 5"}),
        ))
        .await;
    daemon
        .handle(claude_req(
            &env,
            EventKind::TurnEnd,
            "Stop",
            &transcript,
            json!({}),
        ))
        .await;
    daemon.settle().await;
    let still_disarmed = daemon
        .handle(claude_req(
            &env,
            EventKind::Prompt,
            "UserPromptSubmit",
            &transcript,
            json!({"prompt": "turn 6"}),
        ))
        .await;
    assert_eq!(
        additional_context(&still_disarmed),
        None,
        "90k did not re-arm"
    );

    // Drop to 70k (<= 80k) -> re-armed! Then cross 105k -> fires again.
    write_claude_transcript(&transcript, &[(30_000, 40_000, 0, "turn 6")]);
    daemon
        .handle(claude_req(
            &env,
            EventKind::TurnEnd,
            "Stop",
            &transcript,
            json!({}),
        ))
        .await;
    daemon.settle().await;
    write_claude_transcript(&transcript, &[(50_000, 55_000, 0, "turn 7")]);
    daemon
        .handle(claude_req(
            &env,
            EventKind::Prompt,
            "UserPromptSubmit",
            &transcript,
            json!({"prompt": "turn 7"}),
        ))
        .await;
    daemon
        .handle(claude_req(
            &env,
            EventKind::TurnEnd,
            "Stop",
            &transcript,
            json!({}),
        ))
        .await;
    daemon.settle().await;
    let rearmed = daemon
        .handle(claude_req(
            &env,
            EventKind::Prompt,
            "UserPromptSubmit",
            &transcript,
            json!({"prompt": "turn 8"}),
        ))
        .await;
    assert!(
        additional_context(&rearmed).is_some(),
        "re-armed after dropping below hysteresis"
    );
}

#[tokio::test]
async fn state_file_content_and_secret_redaction() {
    let env = Env::new();
    let repo_key = format!("dir:{}", repo_dir(&env).display());
    env.store()
        .upsert_fact(&tkm_store::FactRecord {
            repo_key: tkm_core::model::RepoKey(repo_key),
            fact_id: "fact_cb_1".into(),
            family: "command".into(),
            scope: "\"repo\"".into(),
            text_params: json!({"params":{"command":"cargo test --locked"}}),
            state: tkm_store::FactState::Active,
            score: 10.0,
            confirmations: 5,
            contradictions: 0,
            fire_count: 1,
            fire_sessions: 1,
            state_changed_at: None,
        })
        .unwrap();
    std::fs::create_dir_all(env.paths.global_config.parent().unwrap()).unwrap();
    std::fs::write(
        &env.paths.global_config,
        "[features]\ncontext_budget = true\n",
    )
    .unwrap();

    let transcript = env.dir.path().join("claude.jsonl");
    write_claude_transcript(
        &transcript,
        &[(
            60_000,
            40_000,
            5_000,
            "Deploy with sk-ant-secret1234567890abcdef",
        )],
    );

    let daemon = daemon_with_file_settings(&env);
    daemon
        .handle(claude_req(
            &env,
            EventKind::SessionStart,
            "SessionStart",
            &transcript,
            json!({"source": "startup"}),
        ))
        .await;
    daemon
        .handle(claude_req(
            &env,
            EventKind::Prompt,
            "UserPromptSubmit",
            &transcript,
            json!({"prompt": "Deploy with sk-ant-secret1234567890abcdef"}),
        ))
        .await;
    daemon
        .handle(claude_req(
            &env,
            EventKind::TurnEnd,
            "Stop",
            &transcript,
            json!({}),
        ))
        .await;
    daemon.settle().await;

    let files = state_files_in(&env.paths.data_dir);
    let md_path = files
        .iter()
        .find(|p| p.extension().is_some_and(|e| e == "md"))
        .unwrap();
    let json_path = files
        .iter()
        .find(|p| p.extension().is_some_and(|e| e == "json"))
        .unwrap();
    let md = std::fs::read_to_string(md_path).unwrap();
    let json_text = std::fs::read_to_string(json_path).unwrap();

    for heading in [
        "## Goal",
        "## Decisions",
        "## Open Tasks",
        "## Key Paths",
        "## Verified Facts",
    ] {
        assert!(md.contains(heading), "missing {heading} in:\n{md}");
    }
    assert!(
        !md.contains("sk-ant-secret1234567890abcdef"),
        "secret leaked in md"
    );
    assert!(
        !json_text.contains("sk-ant-secret1234567890abcdef"),
        "secret leaked in json"
    );
    assert!(md.contains("[redacted:anthropic]"), "{md}");
    let parsed: Value = serde_json::from_str(&json_text).unwrap();
    assert_eq!(parsed["context_tokens"], 105_000);
    assert!(
        parsed["verified_facts"]
            .as_array()
            .is_some_and(|a| !a.is_empty())
    );
}

#[tokio::test]
async fn codex_steering_and_post_compaction_reinjection() {
    let env = Env::new();
    std::fs::create_dir_all(env.paths.global_config.parent().unwrap()).unwrap();
    std::fs::write(
        &env.paths.global_config,
        "[features]\ncontext_budget = true\n",
    )
    .unwrap();

    let rollout = env.dir.path().join("rollout.jsonl");
    write_codex_rollout(&rollout, &[(60_000, 40_000, 5_000, "refactor auth")]);

    let daemon = daemon_with_file_settings(&env);
    daemon
        .handle(codex_req(
            &env,
            EventKind::SessionStart,
            "SessionStart",
            &rollout,
            json!({"source": "startup"}),
        ))
        .await;
    daemon
        .handle(codex_req(
            &env,
            EventKind::Prompt,
            "UserPromptSubmit",
            &rollout,
            json!({"prompt": "refactor auth", "turn_id": "t1"}),
        ))
        .await;
    daemon
        .handle(codex_req(
            &env,
            EventKind::TurnEnd,
            "Stop",
            &rollout,
            json!({"turn_id": "t1"}),
        ))
        .await;
    daemon.settle().await;

    let steer = daemon
        .handle(codex_req(
            &env,
            EventKind::Prompt,
            "UserPromptSubmit",
            &rollout,
            json!({"prompt": "continue", "turn_id": "t2"}),
        ))
        .await;
    let parsed: Value = serde_json::from_str(&steer.stdout).expect("codex json reply");
    assert_eq!(
        parsed["hookSpecificOutput"]["hookEventName"],
        "UserPromptSubmit"
    );
    let ctx = parsed["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap();
    assert!(ctx.contains("/compact"), "{ctx}");

    // Now simulate SessionStart(source = "compact") after compaction.
    let compact_start = daemon
        .handle(codex_req(
            &env,
            EventKind::SessionStart,
            "SessionStart",
            &rollout,
            json!({"source": "compact"}),
        ))
        .await;
    daemon.flush_now().await;
    let compact_json: Value =
        serde_json::from_str(&compact_start.stdout).expect("post-compact inject");
    assert_eq!(
        compact_json["hookSpecificOutput"]["hookEventName"],
        "SessionStart"
    );
    let resumed = compact_json["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap();
    assert!(resumed.contains("context-state"), "{resumed}");
    assert!(resumed.contains("refactor auth"), "{resumed}");
}

#[tokio::test]
async fn orchestrator_session_offers_restart_with_state() {
    let env = Env::new();
    std::fs::create_dir_all(env.paths.global_config.parent().unwrap()).unwrap();
    std::fs::write(
        &env.paths.global_config,
        "[features]\ncontext_budget = true\n",
    )
    .unwrap();

    let transcript = env.dir.path().join("claude.jsonl");
    write_claude_transcript(&transcript, &[(60_000, 40_000, 5_000, "implement feature")]);

    let mut start = claude_req(
        &env,
        EventKind::SessionStart,
        "SessionStart",
        &transcript,
        json!({"source": "startup"}),
    );
    start
        .env
        .insert("SUPERORCHESTRATOR_RUN_ID".into(), "run-orch-42".into());
    let mut prompt1 = claude_req(
        &env,
        EventKind::Prompt,
        "UserPromptSubmit",
        &transcript,
        json!({"prompt": "implement feature"}),
    );
    prompt1
        .env
        .insert("SUPERORCHESTRATOR_RUN_ID".into(), "run-orch-42".into());
    let mut stop1 = claude_req(&env, EventKind::TurnEnd, "Stop", &transcript, json!({}));
    stop1
        .env
        .insert("SUPERORCHESTRATOR_RUN_ID".into(), "run-orch-42".into());

    let daemon = daemon_with_file_settings(&env);
    daemon.handle(start).await;
    daemon.handle(prompt1).await;
    daemon.handle(stop1).await;
    daemon.settle().await;

    let steer = daemon
        .handle(claude_req(
            &env,
            EventKind::Prompt,
            "UserPromptSubmit",
            &transcript,
            json!({"prompt": "next"}),
        ))
        .await;
    let text = additional_context(&steer).expect("orchestrator steering");
    assert!(
        text.contains("fork_agent") || text.contains("spawn_agent"),
        "{text}"
    );
    assert!(text.contains("context-state"), "{text}");
}

#[tokio::test]
async fn host_without_injection_channel_writes_state_and_warning() {
    let env = Env::new();
    std::fs::create_dir_all(env.paths.global_config.parent().unwrap()).unwrap();
    std::fs::write(
        &env.paths.global_config,
        "[features]\ncontext_budget = true\n[hosts.claude]\nlevel = \"fold-only\"\n",
    )
    .unwrap();

    let transcript = env.dir.path().join("claude.jsonl");
    write_claude_transcript(&transcript, &[(60_000, 40_000, 5_000, "fold-only work")]);

    let daemon = daemon_with_file_settings(&env);
    daemon
        .handle(claude_req(
            &env,
            EventKind::SessionStart,
            "SessionStart",
            &transcript,
            json!({"source": "startup"}),
        ))
        .await;
    daemon
        .handle(claude_req(
            &env,
            EventKind::Prompt,
            "UserPromptSubmit",
            &transcript,
            json!({"prompt": "fold-only work"}),
        ))
        .await;
    daemon
        .handle(claude_req(
            &env,
            EventKind::TurnEnd,
            "Stop",
            &transcript,
            json!({}),
        ))
        .await;
    daemon.settle().await;
    let reply = daemon
        .handle(claude_req(
            &env,
            EventKind::Prompt,
            "UserPromptSubmit",
            &transcript,
            json!({"prompt": "next"}),
        ))
        .await;
    daemon.flush_now().await;

    assert_eq!(additional_context(&reply), None);
    assert!(!state_files_in(&env.paths.data_dir).is_empty());

    let store = env.store();
    let events = store.list_recent_events(100).unwrap();
    assert!(events.iter().any(|e| e.kind == "context_budget.warning"));
}

#[tokio::test]
async fn live_toggle_mid_session() {
    let env = Env::new();
    let transcript = env.dir.path().join("claude.jsonl");
    write_claude_transcript(&transcript, &[(60_000, 40_000, 5_000, "work")]);

    let daemon = daemon_with_file_settings(&env);
    daemon
        .handle(claude_req(
            &env,
            EventKind::SessionStart,
            "SessionStart",
            &transcript,
            json!({"source": "startup"}),
        ))
        .await;
    daemon
        .handle(claude_req(
            &env,
            EventKind::Prompt,
            "UserPromptSubmit",
            &transcript,
            json!({"prompt": "work"}),
        ))
        .await;
    daemon
        .handle(claude_req(
            &env,
            EventKind::TurnEnd,
            "Stop",
            &transcript,
            json!({}),
        ))
        .await;
    daemon.settle().await;
    assert!(state_files_in(&env.paths.data_dir).is_empty());

    std::fs::create_dir_all(env.paths.global_config.parent().unwrap()).unwrap();
    std::fs::write(
        &env.paths.global_config,
        "[features]\ncontext_budget = true\n",
    )
    .unwrap();

    daemon
        .handle(claude_req(
            &env,
            EventKind::Prompt,
            "UserPromptSubmit",
            &transcript,
            json!({"prompt": "work 2"}),
        ))
        .await;
    daemon
        .handle(claude_req(
            &env,
            EventKind::TurnEnd,
            "Stop",
            &transcript,
            json!({}),
        ))
        .await;
    daemon.settle().await;
    let steer = daemon
        .handle(claude_req(
            &env,
            EventKind::Prompt,
            "UserPromptSubmit",
            &transcript,
            json!({"prompt": "work 3"}),
        ))
        .await;
    assert!(
        additional_context(&steer).is_some(),
        "live toggle must activate context budget"
    );
}

#[test]
fn tui_session_row_renders_context_tokens() {
    let mut state = tkm_ui::model::MonitorState::default();
    state.sessions.push(SessionUpdate {
        host: Host::Claude,
        session_id: "s1".into(),
        turn_id: Some(1),
        repo: Some("repo".into()),
        phase: "active".into(),
        turn_calls: 3,
        envelope: None,
        envelope_samples: None,
        envelope_min_samples: None,
        loop_state: "watching".into(),
        context_tokens: Some(105_000),
    });
    let view = tkm_ui::tui::ViewState::default();
    let backend = ratatui::backend::TestBackend::new(100, 20);
    let mut terminal = ratatui::Terminal::new(backend).unwrap();
    terminal
        .draw(|frame| tkm_ui::tui::render(&state, &view, frame))
        .unwrap();
    let buffer = terminal.backend().buffer();
    let rendered: String = buffer.content().iter().map(|c| c.symbol()).collect();
    assert!(
        rendered.contains("105k"),
        "expected 105k in TUI:\n{rendered}"
    );
}
