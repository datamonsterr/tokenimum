#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::pedantic)]

use tkm_core::ledger::PriceTable;

#[test]
fn cache_rewrite_saving_accounts_for_5m_and_1h_ttls() {
    let table = PriceTable::parse(
        r#"
[models."claude-sonnet-4-6"]
input = 3.0
output = 15.0
cache_read = 0.3
cache_write = 3.75
"#,
    )
    .unwrap();

    // 1M cached tokens, 5m TTL: write (3.75) - read (0.3) = $3.45 saved.
    let saving_5m = table
        .cache_rewrite_saving("claude-sonnet-4-6", 1_000_000, false)
        .expect("known model");
    assert!((saving_5m - 3.45).abs() < 1e-9, "got {saving_5m}");

    // 1M cached tokens, 1h TTL: write (2x input = 6.0) - read (0.3) = $5.70 saved.
    let saving_1h = table
        .cache_rewrite_saving("claude-sonnet-4-6", 1_000_000, true)
        .expect("known model");
    assert!((saving_1h - 5.70).abs() < 1e-9, "got {saving_1h}");

    // Zero tokens costs/saves $0.00.
    assert_eq!(
        table.cache_rewrite_saving("claude-sonnet-4-6", 0, false),
        Some(0.0)
    );

    // Unknown model returns None.
    assert_eq!(
        table.cache_rewrite_saving("unknown-model", 1000, false),
        None
    );
    assert!(table.has_cache_price("claude-sonnet-4-6"));
    assert!(!table.has_cache_price("unknown-model"));
}
