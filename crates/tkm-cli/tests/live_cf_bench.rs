#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::pedantic)]

use serde_json::json;
use std::sync::Arc;
use tkm_core::model::{RepoKey, StopReason};
use tkm_decide::{
    budget::InMemoryLedger,
    cache::Purpose,
    chain::SystemClock,
    client::{DecideRequest, DecisionClient, HttpTransport, Outcome},
    config::{ChainModel, CloudflareConfig, DecideConfig, DecideProvider},
    key::{default_cloudflare_key_file, load_cloudflare_credentials, load_key},
    redact::{RedactContext, Redactor},
};
use tkm_hosts::{HostAdapter, SessionSource};

fn single_cf_client(
    account_id: String,
    token: tkm_decide::key::ApiKey,
    model: &str,
) -> (
    DecisionClient<HttpTransport, SystemClock, Arc<InMemoryLedger>>,
    Arc<InMemoryLedger>,
) {
    let transport = HttpTransport::cloudflare(account_id).unwrap();
    let ledger = Arc::new(InMemoryLedger::default());
    let cfg = DecideConfig {
        backend: DecideProvider::Cloudflare,
        cloudflare: CloudflareConfig {
            flash_model: model.into(),
            model: model.into(),
            escalate_below: 0.0,
            ..CloudflareConfig::default()
        },
        daily_cap_usd: 2.0,
        session_cap_usd: 1.0,
        timeout_ms: 10_000,
        ..DecideConfig::default()
    };
    (
        DecisionClient::new(cfg, Some(token), transport, SystemClock, ledger.clone()),
        ledger,
    )
}

#[tokio::test]
#[ignore = "live: TKM_LIVE=1"]
async fn live_record_flash_clef_jev() {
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

    let or_secret = std::env::var("OPENROUTER_API_KEY").expect("OPENROUTER_API_KEY required");
    let or_key = load_key(Some(or_secret), std::path::Path::new(""), None).unwrap();

    let (flash_client, _flash_ledger) = single_cf_client(
        creds.account_id.clone(),
        creds.token.clone(),
        "@cf/cloudflare/clef-flash",
    );
    let (clef_client, _clef_ledger) =
        single_cf_client(creds.account_id, creds.token, "@cf/cloudflare/clef");

    let jev_ledger = Arc::new(InMemoryLedger::default());
    let jev_client = DecisionClient::new(
        DecideConfig {
            backend: DecideProvider::OpenRouter,
            chain: vec![ChainModel {
                slug: "typesafe/jev-1.14-20261014".into(),
                free_probe: false,
            }],
            daily_cap_usd: 2.0,
            session_cap_usd: 1.0,
            timeout_ms: 10_000,
            ..DecideConfig::default()
        },
        Some(or_key),
        HttpTransport::new().unwrap(),
        SystemClock,
        jev_ledger,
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
    let mut rows = Vec::new();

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
            let req = DecideRequest {
                purpose: Purpose::LoopGuard,
                session_id: id.clone(),
                state: digest,
                questions: questions.clone(),
            };
            let (flash_out, clef_out, jev_out) = tokio::join!(
                flash_client.decide(req.clone()),
                clef_client.decide(req.clone()),
                jev_client.decide(req),
            );
            let encode = |out: Outcome| match out {
                Outcome::Decision(d) => json!({
                    "ok": true,
                    "model": d.model_version,
                    "answers": d.answers,
                    "input_tokens": d.usage.input_tokens,
                    "cost_usd": d.usage.cost,
                    "latency_ms": d.latency_ms,
                }),
                other => json!({ "ok": false, "error": format!("{other:?}") }),
            };
            rows.push(json!({
                "session": id,
                "label_stuck": label,
                "flash": encode(flash_out),
                "clef": encode(clef_out),
                "jev": encode(jev_out),
            }));
        }
    }

    let out_path =
        std::env::var("BENCH_OUT").unwrap_or_else(|_| "/tmp/bench_raw_50.json".to_owned());
    std::fs::write(&out_path, serde_json::to_string_pretty(&rows).unwrap()).unwrap();
    println!("Wrote {} rows to {out_path}", rows.len());
}
