#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::pedantic)]

use std::sync::Arc;
use tkm_core::model::{RepoKey, StopReason};
use tkm_decide::{
    api::{Answer, decision_confidence},
    budget::InMemoryLedger,
    cache::Purpose,
    chain::SystemClock,
    client::{DecideRequest, DecisionClient, HttpTransport, Outcome},
    config::{ChainModel, DecideConfig, DecideProvider},
    key::{default_cloudflare_key_file, load_cloudflare_credentials, load_key},
    redact::{RedactContext, Redactor},
};
use tkm_hosts::{HostAdapter, SessionSource};

#[tokio::test]
#[ignore = "live: TKM_LIVE=1"]
async fn live_cloudflare_bench_fixtures() {
    if std::env::var("TKM_LIVE").ok().as_deref() != Some("1") {
        return;
    }
    let home = std::env::var_os("HOME")
        .map(std::path::PathBuf::from)
        .unwrap_or_default();
    let creds = load_cloudflare_credentials(
        std::env::var("CLOUDFLARE_ACCOUNT_ID").ok(),
        std::env::var("CLOUDFLARE_API_TOKEN").ok(),
        &default_cloudflare_key_file(&home),
    )
    .expect("cloudflare credentials required");

    let transport = HttpTransport::cloudflare(creds.account_id).unwrap();
    let ledger = Arc::new(InMemoryLedger::default());
    let cfg = DecideConfig {
        daily_cap_usd: 2.0,
        session_cap_usd: 1.0,
        timeout_ms: 10_000,
        ..DecideConfig::default()
    };
    let client = DecisionClient::new(
        cfg,
        Some(creds.token),
        transport,
        SystemClock,
        ledger.clone(),
    );

    let root = std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/bench"));
    let mut paths: Vec<_> = std::fs::read_dir(root.join("sessions"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("jsonl"))
        .collect();
    paths.sort();

    let redactor = Redactor::new(RedactContext {
        repo_root: "/synthetic/repo".into(),
        home: "/synthetic/home".into(),
        env: Vec::new(),
    });
    let questions = tkmd::live::judge_questions();

    let mut total = 0usize;
    let mut correct_085 = 0usize;
    let mut correct_050 = 0usize;
    let mut escalated = 0usize;
    let mut errors = 0usize;
    let mut latencies = Vec::new();
    let mut total_cost = 0.0f64;

    for path in paths {
        let id = path.file_stem().unwrap().to_str().unwrap().to_owned();
        let adapter: Box<dyn HostAdapter> = if id.starts_with("claude-") {
            Box::new(tkm_hosts::claude::ClaudeAdapter::new())
        } else {
            Box::new(tkm_hosts::codex::CodexAdapter::new())
        };
        let session = adapter
            .read_session(&SessionSource {
                path,
                session_id: id.clone(),
                cwd: "/synthetic/repo".into(),
                repo_key: RepoKey("synthetic".into()),
                ..SessionSource::default()
            })
            .unwrap();
        for turn in &session.turns {
            let label = match turn.stopped_by {
                StopReason::Interrupted => true,
                StopReason::OwnStop => false,
                _ => continue,
            };
            let digest = tkm_decide::digest::build_digest(
                tkm_decide::digest::DigestInput {
                    prompt: &turn.prompt,
                    calls: &turn.calls,
                    tests: None,
                },
                &redactor,
            );
            total += 1;
            let start = std::time::Instant::now();
            let outcome = client
                .decide(DecideRequest {
                    purpose: Purpose::LoopGuard,
                    session_id: id.clone(),
                    state: digest,
                    questions: questions.clone(),
                })
                .await;
            let wall_ms = start.elapsed().as_millis() as u64;
            latencies.push(wall_ms);
            match outcome {
                Outcome::Decision(d) => {
                    if d.requested_model.contains("clef") && !d.requested_model.contains("flash") {
                        escalated += 1;
                    }
                    let _ = decision_confidence(&d.answers);
                    if let Some(Answer::Noul { noul }) = d.answers.get("stuck") {
                        if (*noul >= 0.85) == label {
                            correct_085 += 1;
                        }
                        if (*noul >= 0.50) == label {
                            correct_050 += 1;
                        }
                    } else {
                        errors += 1;
                    }
                }
                _ => errors += 1,
            }
        }
    }
    for row in ledger.rows() {
        if let Some(c) = row.cost_usd {
            total_cost += c;
        }
    }
    latencies.sort_unstable();
    let p50 = latencies.get(latencies.len() / 2).copied().unwrap_or(0);
    let p95 = latencies
        .get((latencies.len() * 95) / 100)
        .copied()
        .unwrap_or(0);
    println!(
        "CF_BENCH total={total} correct_085={correct_085} correct_050={correct_050} escalated={escalated} errors={errors} total_cost_usd={total_cost:.8} cost_per_1k={:.6} p50_ms={p50} p95_ms={p95} ledger_rows={}",
        total_cost * (1000.0 / total.max(1) as f64),
        ledger.rows().len()
    );
}

#[tokio::test]
#[ignore = "live: TKM_LIVE=1"]
async fn live_jev_bench_fixtures() {
    if std::env::var("TKM_LIVE").ok().as_deref() != Some("1") {
        return;
    }
    let secret = std::env::var("OPENROUTER_API_KEY").expect("OPENROUTER_API_KEY required");
    let key = load_key(Some(secret), std::path::Path::new(""), None).unwrap();

    let transport = HttpTransport::new().unwrap();
    let ledger = Arc::new(InMemoryLedger::default());
    let cfg = DecideConfig {
        backend: DecideProvider::OpenRouter,
        chain: vec![ChainModel {
            slug: "typesafe/jev-1.14-20261014".into(),
            free_probe: false,
        }],
        daily_cap_usd: 2.0,
        session_cap_usd: 1.0,
        timeout_ms: 10_000,
        ..DecideConfig::default()
    };
    let client = DecisionClient::new(cfg, Some(key), transport, SystemClock, ledger.clone());

    let root = std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/bench"));
    let mut paths: Vec<_> = std::fs::read_dir(root.join("sessions"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("jsonl"))
        .collect();
    paths.sort();

    let redactor = Redactor::new(RedactContext {
        repo_root: "/synthetic/repo".into(),
        home: "/synthetic/home".into(),
        env: Vec::new(),
    });
    let questions = tkmd::live::judge_questions();

    let mut total = 0usize;
    let mut correct_085 = 0usize;
    let mut correct_050 = 0usize;
    let mut errors = 0usize;
    let mut latencies = Vec::new();
    let mut total_cost = 0.0f64;

    for path in paths {
        let id = path.file_stem().unwrap().to_str().unwrap().to_owned();
        let adapter: Box<dyn HostAdapter> = if id.starts_with("claude-") {
            Box::new(tkm_hosts::claude::ClaudeAdapter::new())
        } else {
            Box::new(tkm_hosts::codex::CodexAdapter::new())
        };
        let session = adapter
            .read_session(&SessionSource {
                path,
                session_id: id.clone(),
                cwd: "/synthetic/repo".into(),
                repo_key: RepoKey("synthetic".into()),
                ..SessionSource::default()
            })
            .unwrap();
        for turn in &session.turns {
            let label = match turn.stopped_by {
                StopReason::Interrupted => true,
                StopReason::OwnStop => false,
                _ => continue,
            };
            let digest = tkm_decide::digest::build_digest(
                tkm_decide::digest::DigestInput {
                    prompt: &turn.prompt,
                    calls: &turn.calls,
                    tests: None,
                },
                &redactor,
            );
            total += 1;
            let start = std::time::Instant::now();
            let outcome = client
                .decide(DecideRequest {
                    purpose: Purpose::LoopGuard,
                    session_id: id.clone(),
                    state: digest,
                    questions: questions.clone(),
                })
                .await;
            let wall_ms = start.elapsed().as_millis() as u64;
            latencies.push(wall_ms);
            match outcome {
                Outcome::Decision(d) => {
                    if let Some(Answer::Noul { noul }) = d.answers.get("stuck") {
                        if (*noul >= 0.85) == label {
                            correct_085 += 1;
                        }
                        if (*noul >= 0.50) == label {
                            correct_050 += 1;
                        }
                    } else {
                        errors += 1;
                    }
                }
                _ => errors += 1,
            }
        }
    }
    for row in ledger.rows() {
        if let Some(c) = row.cost_usd {
            total_cost += c;
        }
    }
    latencies.sort_unstable();
    let p50 = latencies.get(latencies.len() / 2).copied().unwrap_or(0);
    let p95 = latencies
        .get((latencies.len() * 95) / 100)
        .copied()
        .unwrap_or(0);
    println!(
        "JEV_BENCH total={total} correct_085={correct_085} correct_050={correct_050} errors={errors} total_cost_usd={total_cost:.8} cost_per_1k={:.6} p50_ms={p50} p95_ms={p95} ledger_rows={}",
        total_cost * (1000.0 / total.max(1) as f64),
        ledger.rows().len()
    );
}
