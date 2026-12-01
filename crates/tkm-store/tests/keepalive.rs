#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::pedantic)]

use tkm_store::{KeepalivePingRecord, KeepaliveSavingRecord, KeepaliveSessionRecord, Store};

#[test]
fn store_persists_keepalive_sessions_and_ping_totals() {
    let store = Store::open_in_memory().unwrap();

    store
        .upsert_keepalive_session(&KeepaliveSessionRecord {
            session_key: "sess-1".into(),
            host: "claude".into(),
            login_kind: "api_key".into(),
            status: "active".into(),
            reason: None,
            ttl_seconds: Some(300),
            pings: 1,
            last_seen_at: 1_000,
            last_ping_at: Some(270_000),
        })
        .unwrap();

    store
        .upsert_keepalive_session(&KeepaliveSessionRecord {
            session_key: "sess-2".into(),
            host: "claude".into(),
            login_kind: "oauth_bearer".into(),
            status: "refused".into(),
            reason: Some("OAuth Bearer login is not eligible".into()),
            ttl_seconds: None,
            pings: 0,
            last_seen_at: 2_000,
            last_ping_at: None,
        })
        .unwrap();

    store
        .insert_keepalive_ping(&KeepalivePingRecord {
            session_key: "sess-1".into(),
            host: "claude".into(),
            model: "claude-sonnet-4-6".into(),
            ttl_seconds: 300,
            input_tokens: 10,
            output_tokens: 1,
            cache_read_tokens: 100_000,
            cache_write_tokens: 0,
            cost_usd: Some(0.030045),
            avoided_rewrite_usd: Some(0.345),
            pinged_at: 270_000,
        })
        .unwrap();

    store
        .insert_keepalive_ping(&KeepalivePingRecord {
            session_key: "sess-1".into(),
            host: "claude".into(),
            model: "unknown-model".into(),
            ttl_seconds: 300,
            input_tokens: 10,
            output_tokens: 1,
            cache_read_tokens: 50_000,
            cache_write_tokens: 0,
            cost_usd: None,
            avoided_rewrite_usd: None,
            pinged_at: 540_000,
        })
        .unwrap();

    let sessions = store.list_keepalive_sessions().unwrap();
    assert_eq!(sessions.len(), 2);
    assert!(
        sessions
            .iter()
            .any(|s| s.session_key == "sess-2" && s.status == "refused")
    );

    // Before any resumed idle period, pings are pure cost.
    let totals_before = store.keepalive_totals().unwrap();
    assert_eq!(totals_before.pings, 2);
    assert!((totals_before.gross_cost_usd - 0.030045).abs() < 1e-9);
    assert_eq!(totals_before.unknown_cost_pings, 1);
    assert_eq!(totals_before.realized_saving_usd, 0.0);
    assert!((totals_before.net_saving_usd + 0.030045).abs() < 1e-9);

    store
        .insert_keepalive_saving(&KeepaliveSavingRecord {
            session_key: "sess-1".into(),
            host: "claude".into(),
            model: "claude-sonnet-4-6".into(),
            avoided_rewrite_usd: 0.345,
            realized_at: 300_000,
        })
        .unwrap();

    let totals = store.keepalive_totals().unwrap();
    assert_eq!(totals.pings, 2);
    assert!((totals.gross_cost_usd - 0.030045).abs() < 1e-9);
    assert_eq!(totals.unknown_cost_pings, 1);
    assert!((totals.realized_saving_usd - 0.345).abs() < 1e-9);
    assert!((totals.net_saving_usd - (0.345 - 0.030045)).abs() < 1e-9);
}
