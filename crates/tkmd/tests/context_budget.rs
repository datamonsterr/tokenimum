#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::pedantic)]

mod common;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use common::*;
use serde_json::{Value, json};
use tkm_proto::{EventKind, Host, PROTOCOL_VERSION, Request};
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
    let daemon = tkmd::daemon::Daemon::new(options);
    daemon.start_workers();
    daemon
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
    let store = env.store();
    seed_repo(&store, &repo_key);
    let repo = tkm_core::model::RepoKey(repo_key);
    store
        .insert_candidate_fact(&tkm_store::FactRecord {
            repo_key: repo.clone(),
            fact_id: "boundary:example.com".into(),
            family: "boundary".into(),
            scope: "\"neutral\"".into(),
            text_params: json!({"params": {"hosts": {"example.com": 2}}, "contradiction_streak": 0}),
            state: tkm_store::FactState::Candidate,
            score: 10.0,
            confirmations: 5,
            contradictions: 0,
            fire_count: 1,
            fire_sessions: 1,
            state_changed_at: None,
        })
        .unwrap();
    store
        .transition_fact(&repo, "boundary:example.com", tkm_store::FactState::Active)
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
    // 86,000 tokens crosses the 0.85 * 100,000 = 85,000 prepare threshold for Codex.
    write_codex_rollout(&rollout, &[(50_000, 31_000, 5_000, "refactor auth")]);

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
    assert!(
        ctx.to_ascii_lowercase().contains("compaction is imminent"),
        "{ctx}"
    );
    assert!(ctx.contains("context-state"), "{ctx}");
    assert!(!ctx.contains("run /compact"), "{ctx}");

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

fn write_codex_multi_call_rollout(
    path: &std::path::Path,
    calls: &[(u64, u64, u64, u64)],
    prompt: &str,
) {
    let mut lines = Vec::new();
    lines.push(
        json!({
            "timestamp": "2026-12-01T00:00:00Z",
            "type": "session_meta",
            "payload": {
                "id": "sess-cb-1",
                "cwd": "/tmp/repo",
                "timestamp": "2026-12-01T00:00:00Z"
            }
        })
        .to_string(),
    );
    lines.push(
        json!({
            "timestamp": "2026-12-01T00:00:01Z",
            "type": "event_msg",
            "payload": {
                "type": "task_started",
                "turn_id": "turn-0"
            }
        })
        .to_string(),
    );
    lines.push(
        json!({
            "timestamp": "2026-12-01T00:00:02Z",
            "type": "event_msg",
            "payload": {
                "type": "user_message",
                "message": prompt
            }
        })
        .to_string(),
    );
    let mut cum_input = 0_u64;
    let mut cum_cached = 0_u64;
    let mut cum_write = 0_u64;
    let mut cum_output = 0_u64;
    for (idx, (uncached, cached, cache_write, output)) in calls.iter().enumerate() {
        let total_input = uncached + cached + cache_write;
        cum_input += total_input;
        cum_cached += cached;
        cum_write += cache_write;
        cum_output += output;
        lines.push(
            json!({
                "timestamp": format!("2026-12-01T00:00:{:02}Z", idx + 3),
                "type": "event_msg",
                "payload": {
                    "type": "token_count",
                    "info": {
                        "last_token_usage": {
                            "input_tokens": total_input,
                            "cached_input_tokens": cached,
                            "cache_write_input_tokens": cache_write,
                            "output_tokens": output
                        },
                        "total_token_usage": {
                            "input_tokens": cum_input,
                            "cached_input_tokens": cum_cached,
                            "cache_write_input_tokens": cum_write,
                            "output_tokens": cum_output
                        }
                    }
                }
            })
            .to_string(),
        );
    }
    lines.push(
        json!({
            "timestamp": "2026-12-01T00:01:00Z",
            "type": "event_msg",
            "payload": {
                "type": "task_complete",
                "turn_id": "turn-0"
            }
        })
        .to_string(),
    );
    std::fs::write(path, lines.join("\n") + "\n").unwrap();
}

#[tokio::test]
async fn codex_single_turn_multiple_calls_measures_last_call_context_not_sum() {
    use tkm_core::model::{RepoKey, Turn, Usage};
    use tkm_hosts::codex::CodexAdapter;
    use tkm_hosts::{HostAdapter, SessionSource};
    use tkmd::context_budget::latest_context_tokens;

    let env = Env::new();
    std::fs::create_dir_all(env.paths.global_config.parent().unwrap()).unwrap();
    std::fs::write(
        &env.paths.global_config,
        "[features]\ncontext_budget = true\n",
    )
    .unwrap();

    // 8 model calls in a single turn: 7 calls of 19,000 input + 1 final call of 20,654 input.
    // Cumulative turn input is 153,654 (above 100k threshold), but real context is 20,654.
    let calls = [
        (4_000, 15_000, 0, 200),
        (4_000, 15_000, 0, 200),
        (4_000, 15_000, 0, 200),
        (4_000, 15_000, 0, 200),
        (4_000, 15_000, 0, 200),
        (4_000, 15_000, 0, 200),
        (4_000, 15_000, 0, 200),
        (3_154, 17_000, 500, 300),
    ];
    let rollout = env.dir.path().join("rollout.jsonl");
    write_codex_multi_call_rollout(&rollout, &calls, "fix bug");

    let session = CodexAdapter::new()
        .read_session(&SessionSource {
            agent_home: env.dir.path().to_path_buf(),
            path: rollout.clone(),
            session_id: "sess-cb-1".into(),
            repo_key: RepoKey("repo".into()),
            cwd: repo_dir(&env),
        })
        .unwrap();
    assert_eq!(latest_context_tokens(&session.turns), Some(20_654));
    let expected_turn_total = Usage {
        input: 31_154,
        output: 1_700,
        cache_read: 122_000,
        cache_write: 500,
    };
    assert_eq!(session.turns[0].usage, expected_turn_total);
    assert_eq!(session.usage, expected_turn_total);

    // Fallback: turns without per-call usage still use aggregate turn.usage.
    let fallback_turn = Turn {
        usage: Usage {
            input: 60_000,
            output: 100,
            cache_read: 30_000,
            cache_write: 5_000,
        },
        ..Turn::default()
    };
    assert_eq!(latest_context_tokens(&[fallback_turn]), Some(95_000));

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
            json!({"prompt": "fix bug", "turn_id": "turn-0"}),
        ))
        .await;
    daemon
        .handle(codex_req(
            &env,
            EventKind::TurnEnd,
            "Stop",
            &rollout,
            json!({"turn_id": "turn-0"}),
        ))
        .await;
    daemon.settle().await;
    daemon.flush_now().await;

    let steer = daemon
        .handle(codex_req(
            &env,
            EventKind::Prompt,
            "UserPromptSubmit",
            &rollout,
            json!({"prompt": "continue", "turn_id": "turn-1"}),
        ))
        .await;
    assert_eq!(additional_context(&steer), None);
    assert!(state_files_in(&env.paths.data_dir).is_empty());

    let events = env.store().list_recent_events(100).unwrap();
    assert!(!events.iter().any(|e| e.kind == "context_budget.crossed"));
}

#[tokio::test]
async fn codex_compaction_without_prior_crossing_writes_state_and_reinjects() {
    let env = Env::new();
    std::fs::create_dir_all(env.paths.global_config.parent().unwrap()).unwrap();
    std::fs::write(
        &env.paths.global_config,
        "[features]\ncontext_budget = true\n\n[context_budget]\nthreshold_tokens = 35000\n",
    )
    .unwrap();

    let rollout = env.dir.path().join("rollout.jsonl");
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
            json!({"prompt": "implement backlog fix", "turn_id": "t1"}),
        ))
        .await;
    daemon
        .handle(codex_req(
            &env,
            EventKind::ToolDone,
            "PostToolUse",
            &rollout,
            json!({
                "turn_id": "t1",
                "tool_name": "apply_patch",
                "tool_use_id": "call_1",
                "tool_input": {
                    "command": "*** Begin Patch\n*** Update File: src/lib.rs\n@@\n-a\n+b\n*** End Patch\n"
                },
                "tool_response": "Success. Updated the following files:\nM src/lib.rs\n"
            }),
        ))
        .await;

    // No TurnEnd / crossing has occurred yet, so no state file exists before compaction.
    assert!(state_files_in(&env.paths.data_dir).is_empty());

    let compact_reply = daemon
        .handle(codex_req(
            &env,
            EventKind::SessionStart,
            "SessionStart",
            &rollout,
            json!({"source": "compact"}),
        ))
        .await;
    daemon.flush_now().await;

    let parsed: Value = serde_json::from_str(&compact_reply.stdout).expect("codex json reply");
    assert_eq!(
        parsed["hookSpecificOutput"]["hookEventName"],
        "SessionStart"
    );
    let resumed = parsed["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .expect("additionalContext present on SessionStart(compact)");
    assert!(
        resumed.contains("[tokenimum context budget] Session compacted. Resume from state file:"),
        "{resumed}"
    );
    assert!(resumed.contains("context-state"), "{resumed}");
    assert!(resumed.contains("implement backlog fix"), "{resumed}");
    assert!(resumed.contains("src/lib.rs"), "{resumed}");

    let files = state_files_in(&env.paths.data_dir);
    let md_path = files
        .iter()
        .find(|p| p.extension().is_some_and(|ext| ext == "md"))
        .expect("markdown state file written");
    let json_path = files
        .iter()
        .find(|p| p.extension().is_some_and(|ext| ext == "json"))
        .expect("json state file written");

    let md_text = std::fs::read_to_string(md_path).unwrap();
    assert!(md_text.contains("implement backlog fix"), "{md_text}");
    assert!(md_text.contains("src/lib.rs"), "{md_text}");

    let state_json: Value =
        serde_json::from_str(&std::fs::read_to_string(json_path).unwrap()).unwrap();
    assert_eq!(state_json["goal"], "implement backlog fix");
    assert!(
        state_json["key_paths"]
            .as_array()
            .is_some_and(|paths| paths.iter().any(|p| p == "src/lib.rs")),
        "{state_json}"
    );

    let events = env.store().list_recent_events(100).unwrap();
    assert!(
        events
            .iter()
            .any(|e| e.kind == "context_budget.state_written"),
        "missing context_budget.state_written event"
    );
    assert!(
        events.iter().any(|e| e.kind == "context_budget.compacted"),
        "missing context_budget.compacted event"
    );
}

#[tokio::test]
async fn codex_compacts_twice_refreshes_state_file() {
    let env = Env::new();
    std::fs::create_dir_all(env.paths.global_config.parent().unwrap()).unwrap();
    std::fs::write(
        &env.paths.global_config,
        "[features]\ncontext_budget = true\n",
    )
    .unwrap();

    let rollout = env.dir.path().join("rollout.jsonl");
    write_codex_rollout(&rollout, &[(10_000, 1_000, 500, "implement backlog fix")]);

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
            json!({"prompt": "implement backlog fix", "turn_id": "t1"}),
        ))
        .await;
    daemon
        .handle(codex_req(
            &env,
            EventKind::ToolDone,
            "PostToolUse",
            &rollout,
            json!({
                "turn_id": "t1",
                "tool_name": "apply_patch",
                "tool_use_id": "call_1",
                "tool_input": {
                    "command": "*** Begin Patch\n*** Update File: src/lib.rs\n@@\n-a\n+b\n*** End Patch\n"
                },
                "tool_response": "Success. Updated the following files:\nM src/lib.rs\n"
            }),
        ))
        .await;

    // First compaction writes the initial state file.
    let compact_1 = daemon
        .handle(codex_req(
            &env,
            EventKind::SessionStart,
            "SessionStart",
            &rollout,
            json!({"source": "compact"}),
        ))
        .await;
    daemon.flush_now().await;
    let parsed_1: Value = serde_json::from_str(&compact_1.stdout).expect("first compact reply");
    let resumed_1 = parsed_1["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .expect("additionalContext present on first SessionStart(compact)");
    assert!(resumed_1.contains("src/lib.rs"), "{resumed_1}");

    // New PostToolUse path arrives between compactions.
    daemon
        .handle(codex_req(
            &env,
            EventKind::ToolDone,
            "PostToolUse",
            &rollout,
            json!({
                "turn_id": "t2",
                "tool_name": "apply_patch",
                "tool_use_id": "call_2",
                "tool_input": {
                    "command": "*** Begin Patch\n*** Update File: src/main.rs\n@@\n-x\n+y\n*** End Patch\n"
                },
                "tool_response": "Success. Updated the following files:\nM src/main.rs\n"
            }),
        ))
        .await;

    // Second compaction should refresh the state file and inject the updated summary.
    let compact_2 = daemon
        .handle(codex_req(
            &env,
            EventKind::SessionStart,
            "SessionStart",
            &rollout,
            json!({"source": "compact"}),
        ))
        .await;
    daemon.flush_now().await;
    let parsed_2: Value = serde_json::from_str(&compact_2.stdout).expect("second compact reply");
    assert_eq!(
        parsed_2["hookSpecificOutput"]["hookEventName"],
        "SessionStart"
    );
    let resumed_2 = parsed_2["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .expect("additionalContext present on second SessionStart(compact)");
    assert!(
        resumed_2.contains("src/main.rs"),
        "second compact reply should include new key path: {resumed_2}"
    );

    let files = state_files_in(&env.paths.data_dir);
    let json_path = files
        .iter()
        .find(|p| p.extension().is_some_and(|ext| ext == "json"))
        .expect("json state file written");
    let state_json: Value =
        serde_json::from_str(&std::fs::read_to_string(json_path).unwrap()).unwrap();
    assert!(
        state_json["key_paths"]
            .as_array()
            .is_some_and(|paths| paths.iter().any(|p| p == "src/main.rs")),
        "on-disk JSON should include new key path: {state_json}"
    );

    let events = env.store().list_recent_events(100).unwrap();
    let state_written_count = events
        .iter()
        .filter(|e| e.kind == "context_budget.state_written")
        .count();
    assert_eq!(
        state_written_count, 2,
        "expected 2 context_budget.state_written events, got {state_written_count}"
    );
}

#[tokio::test]
async fn codex_compaction_state_includes_goal_decisions_open_tasks_and_key_paths() {
    let env = Env::new();
    std::fs::create_dir_all(env.paths.global_config.parent().unwrap()).unwrap();
    std::fs::write(
        &env.paths.global_config,
        "[features]\ncontext_budget = true\n\n[context_budget]\nthreshold_tokens = 35000\n",
    )
    .unwrap();

    let rollout = env.dir.path().join("rollout.jsonl");
    let rollout_lines = [
        json!({
            "timestamp": "2026-12-02T00:00:00Z",
            "type": "session_meta",
            "payload": {
                "id": "codex-sess-1",
                "cwd": repo_dir(&env),
                "originator": "codex_exec"
            }
        })
        .to_string(),
        json!({
            "timestamp": "2026-12-02T00:00:05Z",
            "type": "event_msg",
            "payload": {
                "type": "item_completed",
                "turn_id": "t1",
                "item": {
                    "type": "AgentMessage",
                    "id": "msg_1",
                    "content": [{
                        "type": "Text",
                        "text": "Updated parser and validator; next running cargo test to check regressions."
                    }],
                    "phase": "commentary"
                }
            }
        })
        .to_string(),
    ];
    std::fs::write(&rollout, rollout_lines.join("\n") + "\n").unwrap();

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
            json!({"prompt": "fix codex context state content", "turn_id": "t1"}),
        ))
        .await;
    daemon
        .handle(codex_req(
            &env,
            EventKind::ToolDone,
            "PostToolUse",
            &rollout,
            json!({
                "turn_id": "t1",
                "tool_name": "apply_patch",
                "tool_use_id": "call_1",
                "tool_input": {
                    "command": "*** Begin Patch\n*** Update File: src/parser.rs\n@@\n-a\n+b\n*** Add File: src/validator.rs\n+pub fn ok() {}\n*** End Patch\n"
                },
                "tool_response": "Success. Updated the following files:\nM src/parser.rs\nA src/validator.rs\n"
            }),
        ))
        .await;
    daemon
        .handle(codex_req(
            &env,
            EventKind::ToolDone,
            "PostToolUse",
            &rollout,
            json!({
                "turn_id": "t1",
                "tool_name": "Bash",
                "tool_use_id": "call_2",
                "tool_input": {
                    "command": "cargo test"
                },
                "tool_response": "{\"exit_code\":1,\"output\":\"test failed\"}"
            }),
        ))
        .await;

    let compact_reply = daemon
        .handle(codex_req(
            &env,
            EventKind::SessionStart,
            "SessionStart",
            &rollout,
            json!({"source": "compact"}),
        ))
        .await;
    daemon.flush_now().await;

    let parsed: Value = serde_json::from_str(&compact_reply.stdout).expect("codex json reply");
    let resumed = parsed["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .expect("additionalContext present on SessionStart(compact)");

    assert!(
        resumed.contains("Goal: fix codex context state content"),
        "{resumed}"
    );
    assert!(
        resumed.contains(
            "Decisions: Updated parser and validator; next running cargo test to check regressions."
        ),
        "{resumed}"
    );
    assert!(
        resumed.contains("Open tasks: Resolve failing call: cargo test"),
        "{resumed}"
    );
    assert!(resumed.contains("src/parser.rs"), "{resumed}");
    assert!(resumed.contains("src/validator.rs"), "{resumed}");
    assert!(
        resumed.contains("Read the state file for full details."),
        "{resumed}"
    );

    let files = state_files_in(&env.paths.data_dir);
    let json_path = files
        .iter()
        .find(|p| p.extension().is_some_and(|ext| ext == "json"))
        .expect("json state file written");
    let state_json: Value =
        serde_json::from_str(&std::fs::read_to_string(json_path).unwrap()).unwrap();
    assert_eq!(state_json["goal"], "fix codex context state content");
    assert!(
        state_json["decisions"]
            .as_array()
            .is_some_and(|d| d.iter().any(|v| v
                .as_str()
                .unwrap_or("")
                .contains("Updated parser and validator"))),
        "{state_json}"
    );
    assert!(
        state_json["open_tasks"]
            .as_array()
            .is_some_and(|t| t.iter().any(|v| v == "Resolve failing call: cargo test")),
        "{state_json}"
    );
    assert!(
        state_json["key_paths"]
            .as_array()
            .is_some_and(|p| p.iter().any(|v| v == "src/parser.rs")
                && p.iter().any(|v| v == "src/validator.rs")),
        "{state_json}"
    );
}

#[tokio::test]
async fn codex_later_success_clears_failing_call_open_task_and_shell_edits_add_key_paths() {
    let env = Env::new();
    std::fs::create_dir_all(env.paths.global_config.parent().unwrap()).unwrap();
    std::fs::write(
        &env.paths.global_config,
        "[features]\ncontext_budget = true\n\n[context_budget]\nthreshold_tokens = 35000\n",
    )
    .unwrap();

    let rollout = env.dir.path().join("rollout.jsonl");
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
            json!({"prompt": "fix failing test", "turn_id": "t1"}),
        ))
        .await;
    daemon
        .handle(codex_req(
            &env,
            EventKind::ToolDone,
            "PostToolUse",
            &rollout,
            json!({
                "turn_id": "t1",
                "tool_name": "Bash",
                "tool_use_id": "call_fail",
                "tool_input": {"command": "cargo test -p tkmd"},
                "tool_response": "{\"exit_code\":1,\"output\":\"failed\"}"
            }),
        ))
        .await;
    daemon
        .handle(codex_req(
            &env,
            EventKind::ToolDone,
            "PostToolUse",
            &rollout,
            json!({
                "turn_id": "t1",
                "tool_name": "Bash",
                "tool_use_id": "call_edit",
                "tool_input": {"command": "sed -i 's/old/new/' src/fix.rs"},
                "tool_response": "{\"exit_code\":0,\"output\":\"\"}"
            }),
        ))
        .await;
    daemon
        .handle(codex_req(
            &env,
            EventKind::ToolDone,
            "PostToolUse",
            &rollout,
            json!({
                "turn_id": "t1",
                "tool_name": "Bash",
                "tool_use_id": "call_pass",
                "tool_input": {"command": "cargo test -p tkmd"},
                "tool_response": "{\"exit_code\":0,\"output\":\"ok\"}"
            }),
        ))
        .await;
    daemon
        .handle(codex_req(
            &env,
            EventKind::TurnEnd,
            "Stop",
            &rollout,
            json!({"turn_id": "t1", "last_assistant_message": "Fixed src/fix.rs and cargo test -p tkmd passed."}),
        ))
        .await;

    let compact_reply = daemon
        .handle(codex_req(
            &env,
            EventKind::SessionStart,
            "SessionStart",
            &rollout,
            json!({"source": "compact"}),
        ))
        .await;
    let parsed: Value = serde_json::from_str(&compact_reply.stdout).expect("codex json reply");
    let resumed = parsed["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .expect("additionalContext present");

    assert!(resumed.contains("src/fix.rs"), "{resumed}");
    assert!(
        resumed.contains("Decisions: Fixed src/fix.rs and cargo test -p tkmd passed."),
        "{resumed}"
    );
    assert!(
        !resumed.contains("Resolve failing call: cargo test -p tkmd"),
        "later success should clear open task: {resumed}"
    );
}

#[tokio::test]
async fn codex_exec_nested_failing_call_surfaces_in_open_tasks_after_compaction() {
    let env = Env::new();
    std::fs::create_dir_all(env.paths.global_config.parent().unwrap()).unwrap();
    std::fs::write(
        &env.paths.global_config,
        "[features]\ncontext_budget = true\n\n[context_budget]\nthreshold_tokens = 35000\n",
    )
    .unwrap();

    let rollout = env.dir.path().join("rollout.jsonl");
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
            json!({"prompt": "fix downstream regression tests", "turn_id": "t1"}),
        ))
        .await;
    daemon
        .handle(codex_req(
            &env,
            EventKind::ToolDone,
            "PostToolUse",
            &rollout,
            json!({
                "turn_id": "t1",
                "tool_name": "exec",
                "tool_use_id": "call_exec_fail",
                "tool_input": "text(await tools.exec_command({cmd:\"pytest -q tests/test_downstream_regressions.py\"}))",
                "tool_response": [
                    {
                        "type": "input_text",
                        "text": "Script completed\nWall time 0.7 seconds\nOutput:\n"
                    },
                    {
                        "type": "input_text",
                        "text": "{\"chunk_id\":\"fef0f0\",\"wall_time_seconds\":0.50,\"exit_code\":1,\"original_token_count\":1693,\"output\":\"FFFFFFFFFFFF   [100%]\\n=== FAILURES ===...\"}"
                    }
                ]
            }),
        ))
        .await;

    let compact_reply = daemon
        .handle(codex_req(
            &env,
            EventKind::SessionStart,
            "SessionStart",
            &rollout,
            json!({"source": "compact"}),
        ))
        .await;
    let parsed: Value = serde_json::from_str(&compact_reply.stdout).expect("codex json reply");
    let resumed = parsed["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .expect("additionalContext present on SessionStart(compact)");

    assert!(
        resumed.contains(
            "Open tasks: Resolve failing call: pytest -q tests/test_downstream_regressions.py"
        ),
        "{resumed}"
    );
}

#[tokio::test]
async fn codex_rollout_exec_open_tasks_without_post_tool_use() {
    let env = Env::new();
    std::fs::create_dir_all(env.paths.global_config.parent().unwrap()).unwrap();
    std::fs::write(
        &env.paths.global_config,
        "[features]\ncontext_budget = true\n\n[context_budget]\nthreshold_tokens = 35000\n",
    )
    .unwrap();

    let rollout = env.dir.path().join("rollout.jsonl");
    let rollout_lines = [
        json!({
            "timestamp": "2026-12-02T00:00:00Z",
            "type": "session_meta",
            "payload": {
                "id": "codex-sess-rollout-open-tasks",
                "cwd": env.dir.path().to_string_lossy(),
                "originator": "codex_exec"
            }
        })
        .to_string(),
        json!({
            "timestamp": "2026-12-02T00:00:01Z",
            "type": "response_item",
            "payload": {
                "type": "custom_tool_call",
                "status": "completed",
                "call_id": "call_exec_1",
                "name": "exec",
                "input": "text(await tools.exec_command({cmd:\"pytest -q tests/x.py\"}))"
            }
        })
        .to_string(),
        json!({
            "timestamp": "2026-12-02T00:00:02Z",
            "type": "response_item",
            "payload": {
                "type": "custom_tool_call_output",
                "call_id": "call_exec_1",
                "output": [
                    {
                        "type": "input_text",
                        "text": "Script completed\nWall time 0.5 seconds\nOutput:\n"
                    },
                    {
                        "type": "input_text",
                        "text": "{\"chunk_id\":\"a\",\"exit_code\":1,\"output\":\"F\"}"
                    }
                ]
            }
        })
        .to_string(),
        json!({
            "timestamp": "2026-12-02T00:00:03Z",
            "type": "compacted",
            "payload": {
                "message": "compacted"
            }
        })
        .to_string(),
    ];
    std::fs::write(&rollout, rollout_lines.join("\n") + "\n").unwrap();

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
            json!({"prompt": "fix failing pytest suite", "turn_id": "t1"}),
        ))
        .await;

    let compact_reply = daemon
        .handle(codex_req(
            &env,
            EventKind::SessionStart,
            "SessionStart",
            &rollout,
            json!({"source": "compact"}),
        ))
        .await;
    let parsed: Value = serde_json::from_str(&compact_reply.stdout).expect("codex json reply");
    let resumed = parsed["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .expect("additionalContext present on SessionStart(compact)");

    assert!(
        resumed.contains("Open tasks: Resolve failing call: pytest -q tests/x.py"),
        "{resumed}"
    );
}

#[tokio::test]
async fn codex_rollout_exec_later_success_clears_and_heredoc_uses_first_line() {
    let env = Env::new();
    std::fs::create_dir_all(env.paths.global_config.parent().unwrap()).unwrap();
    std::fs::write(
        &env.paths.global_config,
        "[features]\ncontext_budget = true\n\n[context_budget]\nthreshold_tokens = 35000\n",
    )
    .unwrap();

    let rollout = env.dir.path().join("rollout.jsonl");
    let rollout_lines = [
        json!({
            "timestamp": "2026-12-02T00:00:00Z",
            "type": "session_meta",
            "payload": {
                "id": "codex-sess-rollout-clear-heredoc",
                "cwd": env.dir.path().to_string_lossy(),
                "originator": "codex_exec"
            }
        })
        .to_string(),
        json!({
            "timestamp": "2026-12-02T00:00:01Z",
            "type": "response_item",
            "payload": {
                "type": "custom_tool_call",
                "status": "completed",
                "call_id": "call_1",
                "name": "exec",
                "input": "text(await tools.exec_command({cmd:\"pytest -q tests/x.py\"}))"
            }
        })
        .to_string(),
        json!({
            "timestamp": "2026-12-02T00:00:02Z",
            "type": "response_item",
            "payload": {
                "type": "custom_tool_call_output",
                "call_id": "call_1",
                "output": [
                    {"type": "input_text", "text": "Script completed\nWall time 0.5 seconds\nOutput:\n"},
                    {"type": "input_text", "text": "{\"chunk_id\":\"a\",\"exit_code\":1,\"output\":\"F\"}"}
                ]
            }
        })
        .to_string(),
        json!({
            "timestamp": "2026-12-02T00:00:03Z",
            "type": "response_item",
            "payload": {
                "type": "custom_tool_call",
                "status": "completed",
                "call_id": "call_2",
                "name": "exec",
                "input": "text(await tools.exec_command({cmd:\"cat > tests/test_downstream_regressions.py <<'EOF'\\nimport pytest\\ndef test_ok():\\n    assert False\\nEOF\"}))"
            }
        })
        .to_string(),
        json!({
            "timestamp": "2026-12-02T00:00:04Z",
            "type": "response_item",
            "payload": {
                "type": "custom_tool_call_output",
                "call_id": "call_2",
                "output": [
                    {"type": "input_text", "text": "Script completed\nWall time 0.3 seconds\nOutput:\n"},
                    {"type": "input_text", "text": "{\"chunk_id\":\"b\",\"exit_code\":1,\"output\":\"permission denied\"}"}
                ]
            }
        })
        .to_string(),
        json!({
            "timestamp": "2026-12-02T00:00:05Z",
            "type": "response_item",
            "payload": {
                "type": "custom_tool_call",
                "status": "completed",
                "call_id": "call_3",
                "name": "exec",
                "input": "text(await tools.exec_command({cmd:\"pytest -q tests/x.py\"}))"
            }
        })
        .to_string(),
        json!({
            "timestamp": "2026-12-02T00:00:06Z",
            "type": "response_item",
            "payload": {
                "type": "custom_tool_call_output",
                "call_id": "call_3",
                "output": [
                    {"type": "input_text", "text": "Script completed\nWall time 0.4 seconds\nOutput:\n"},
                    {"type": "input_text", "text": "{\"chunk_id\":\"c\",\"exit_code\":0,\"output\":\"1 passed\"}"}
                ]
            }
        })
        .to_string(),
        json!({
            "timestamp": "2026-12-02T00:00:07Z",
            "type": "compacted",
            "payload": {
                "message": "compacted"
            }
        })
        .to_string(),
    ];
    std::fs::write(&rollout, rollout_lines.join("\n") + "\n").unwrap();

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
            json!({"prompt": "fix failing pytest suite", "turn_id": "t1"}),
        ))
        .await;

    let compact_reply = daemon
        .handle(codex_req(
            &env,
            EventKind::SessionStart,
            "SessionStart",
            &rollout,
            json!({"source": "compact"}),
        ))
        .await;
    let parsed: Value = serde_json::from_str(&compact_reply.stdout).expect("codex json reply");
    let resumed = parsed["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .expect("additionalContext present on SessionStart(compact)");

    assert!(
        !resumed.contains("pytest -q tests/x.py"),
        "cleared failing call should not remain in open tasks: {resumed}"
    );
    assert!(
        resumed.contains(
            "Open tasks: Resolve failing call: cat > tests/test_downstream_regressions.py <<'EOF'"
        ),
        "{resumed}"
    );
    assert!(
        !resumed.contains("import pytest") && !resumed.contains("assert False"),
        "heredoc body should not appear in open tasks: {resumed}"
    );
}
