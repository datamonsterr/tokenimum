#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::pedantic)]

use tkm_store::{RoutingTurnRecord, Store};

#[test]
fn store_persists_routing_turns_and_totals() {
    let store = Store::open_in_memory().unwrap();

    store
        .insert_routing_turn(&RoutingTurnRecord {
            session_key: "sess-1".into(),
            host: "claude".into(),
            original_model: "claude-opus-5-5".into(),
            routed_model: "claude-sonnet-5-5".into(),
            decision: "downgraded".into(),
            confidence: Some(0.92),
            estimated_saving_usd: 0.045,
            realized_cost_usd: Some(0.015),
            routed_at: 1_000,
        })
        .unwrap();

    store
        .insert_routing_turn(&RoutingTurnRecord {
            session_key: "sess-1".into(),
            host: "claude".into(),
            original_model: "claude-opus-5-5".into(),
            routed_model: "claude-sonnet-5-5".into(),
            decision: "sticky_cheap".into(),
            confidence: Some(0.88),
            estimated_saving_usd: 0.030,
            realized_cost_usd: Some(0.012),
            routed_at: 2_000,
        })
        .unwrap();

    store
        .insert_routing_turn(&RoutingTurnRecord {
            session_key: "sess-1".into(),
            host: "claude".into(),
            original_model: "claude-opus-5-5".into(),
            routed_model: "claude-opus-5-5".into(),
            decision: "always_strong".into(),
            confidence: None,
            estimated_saving_usd: 0.0,
            realized_cost_usd: Some(0.080),
            routed_at: 3_000,
        })
        .unwrap();

    let rows = store.list_routing_turns(10).unwrap();
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0].decision, "always_strong");
    assert_eq!(rows[2].routed_model, "claude-sonnet-5-5");

    let totals = store.routing_totals().unwrap();
    assert_eq!(totals.total_turns, 3);
    assert_eq!(totals.routed_turns, 2);
    assert!((totals.net_estimated_saving_usd - 0.075).abs() < 1e-9);
    assert!((totals.total_realized_cost_usd - 0.107).abs() < 1e-9);
}
