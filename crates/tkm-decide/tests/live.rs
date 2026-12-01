#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used)]
//! Opt-in probes only: default CI never contacts the network.
use std::collections::BTreeMap;
use tkm_decide::{
    api::{self, DecisionsRequest, DecisionsResponse, ProviderPrefs, Question},
    client::{HttpTransport, Transport},
    key::load_key,
};
async fn probe(model: &str) {
    if std::env::var("TKM_LIVE").ok().as_deref() != Some("1") {
        return;
    }
    let Ok(value) = std::env::var("OPENROUTER_API_KEY") else {
        return;
    };
    if value.trim().is_empty() {
        return;
    }
    let key = load_key(Some(value), std::path::Path::new("unused"), None).unwrap();
    let request = DecisionsRequest {
        model: model.into(),
        state: serde_json::json!("Synthetic probe: a green circle."),
        questions: BTreeMap::from([(
            "green".into(),
            Question::Noul {
                instructions: "Is the described circle green?".into(),
                criteria: None,
            },
        )]),
        provider: Some(ProviderPrefs::default()),
        session_id: Some("tkm-live-probe".into()),
        user: None,
    };
    let transport = HttpTransport::new().unwrap();
    let reply = tokio::time::timeout(
        std::time::Duration::from_secs(15),
        transport.post_decision(&key, serde_json::to_string(&request).unwrap()),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(
        reply.status, 200,
        "live model {model} returned status {}",
        reply.status
    );
    let response: DecisionsResponse = serde_json::from_str(&reply.body).unwrap();
    api::validate(&request.questions, &response).unwrap();
}
#[tokio::test]
#[ignore = "live: TKM_LIVE=1"]
async fn live_pplx_flash_free() {
    probe("perplexity/pplx-decider-flash-v1.3:free").await;
}
#[tokio::test]
#[ignore = "live: TKM_LIVE=1"]
async fn live_pplx_dated() {
    probe("perplexity/pplx-decider-flash-v1.2-20261016").await;
}
#[tokio::test]
#[ignore = "live: TKM_LIVE=1"]
async fn live_jev_dated() {
    probe("typesafe/jev-1.14-20261014").await;
}

async fn probe_cloudflare(model: &str) {
    if std::env::var("TKM_LIVE").ok().as_deref() != Some("1") {
        return;
    }
    let home = std::env::var_os("HOME")
        .map(std::path::PathBuf::from)
        .unwrap_or_default();
    let key_file = tkm_decide::key::default_cloudflare_key_file(&home);
    let Ok(creds) = tkm_decide::key::load_cloudflare_credentials(
        std::env::var("CLOUDFLARE_ACCOUNT_ID").ok(),
        std::env::var("CLOUDFLARE_API_TOKEN").ok(),
        &key_file,
    ) else {
        return;
    };
    let request = tkm_decide::api::CloudflareRequest {
        model: tkm_decide::api::cloudflare_model_selector(model).into(),
        state: serde_json::json!("Synthetic probe: a green circle."),
        questions: BTreeMap::from([(
            "green".into(),
            Question::Noul {
                instructions: "Is the described circle green?".into(),
                criteria: None,
            },
        )]),
    };
    let transport = HttpTransport::cloudflare(creds.account_id).unwrap();
    let reply = tokio::time::timeout(
        std::time::Duration::from_secs(15),
        transport.post_model_decision(
            &creds.token,
            model,
            serde_json::to_string(&request).unwrap(),
        ),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(
        reply.status, 200,
        "live Cloudflare model {model} returned status {}",
        reply.status
    );
    let response = tkm_decide::api::parse_cloudflare_response(&reply.body, model).unwrap();
    api::validate(&request.questions, &response).unwrap();
}

#[tokio::test]
#[ignore = "live: TKM_LIVE=1"]
async fn live_cloudflare_clef_flash() {
    probe_cloudflare("@cf/cloudflare/clef-flash").await;
}

#[tokio::test]
#[ignore = "live: TKM_LIVE=1"]
async fn live_cloudflare_clef() {
    probe_cloudflare("@cf/cloudflare/clef").await;
}

#[tokio::test]
#[ignore = "live: TKM_LIVE=1"]
async fn live_cloudflare_clairic() {
    if std::env::var("TKM_LIVE").ok().as_deref() != Some("1") {
        return;
    }
    let home = std::env::var_os("HOME")
        .map(std::path::PathBuf::from)
        .unwrap_or_default();
    let key_file = tkm_decide::key::default_cloudflare_key_file(&home);
    let Ok(creds) = tkm_decide::key::load_cloudflare_credentials(
        std::env::var("CLOUDFLARE_ACCOUNT_ID").ok(),
        std::env::var("CLOUDFLARE_API_TOKEN").ok(),
        &key_file,
    ) else {
        return;
    };
    let request = tkm_decide::api::ClairicRequest {
        model: tkm_decide::api::cloudflare_model_selector("@cf/cloudflare/clairic").into(),
        state: "Bash | pytest | 1 | command not found\nBash | uv run pytest | 0 | 3 passed".into(),
        fields: BTreeMap::from([(
            "form_repairs".into(),
            tkm_decide::api::ClairicFieldSpec {
                field_type: "list".into(),
                instructions: Some("Commands that failed and were repaired.".into()),
                nullable: None,
                items: Some(serde_json::json!({
                    "type": "object",
                    "properties": {
                        "intent": { "type": "enum", "enum": ["run_tests", "run_build"] },
                        "bad_form": { "type": "text" },
                        "good_form": { "type": "text" }
                    }
                })),
                max_items: Some(3),
                properties: None,
                enum_values: None,
                pattern: None,
            },
        )]),
    };
    let transport = HttpTransport::cloudflare(creds.account_id).unwrap();
    let reply = tokio::time::timeout(
        std::time::Duration::from_secs(20),
        transport.post_model_decision(
            &creds.token,
            "@cf/cloudflare/clairic",
            serde_json::to_string(&request).unwrap(),
        ),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(
        reply.status, 200,
        "live Clairic returned status {}: {}",
        reply.status, reply.body
    );
    let response =
        tkm_decide::api::parse_clairic_response(&reply.body, "@cf/cloudflare/clairic").unwrap();
    assert!(response.answers.contains_key("form_repairs"));
}
