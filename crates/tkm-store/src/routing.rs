//! Model routing turn ledger persistence (#42).

use rusqlite::params;

use crate::{Store, StoreError};

/// One recorded proxy turn evaluated by the model router.
#[derive(Debug, Clone, PartialEq)]
pub struct RoutingTurnRecord {
    /// Conversation/session key.
    pub session_key: String,
    /// Harness name (for example `claude`).
    pub host: String,
    /// Original model requested by the harness.
    pub original_model: String,
    /// Model actually sent upstream.
    pub routed_model: String,
    /// Routing decision (`downgraded`, `sticky_cheap`, `always_strong`, `cost_rejected`,
    /// `low_confidence`, `complex`, `timeout`, `error`, `unknown_model`, etc.).
    pub decision: String,
    /// Clef decision confidence in `[0.0, 1.0]`, when a decision was returned.
    pub confidence: Option<f64>,
    /// Estimated per-turn saving in US dollars (including prompt-cache effects).
    pub estimated_saving_usd: f64,
    /// Realized cost in US dollars computed from the upstream response usage, when available.
    pub realized_cost_usd: Option<f64>,
    /// Turn timestamp, Unix milliseconds.
    pub routed_at: i64,
}

/// Aggregate model routing ledger totals.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RoutingTotals {
    /// Total number of turns evaluated by the router.
    pub total_turns: u64,
    /// Number of turns downgraded to a cheaper model (`routed_model != original_model`).
    pub routed_turns: u64,
    /// Sum of estimated savings in US dollars across routed turns.
    pub net_estimated_saving_usd: f64,
    /// Sum of realized upstream costs in US dollars across turns with priced usage.
    pub total_realized_cost_usd: f64,
}

impl Store {
    /// Record one evaluated proxy turn in the routing ledger.
    ///
    /// # Errors
    /// Returns a [`StoreError`] on SQLite failure.
    pub fn insert_routing_turn(&self, turn: &RoutingTurnRecord) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO routing_turns (
                session_key, host, original_model, routed_model, decision,
                confidence, estimated_saving_usd, realized_cost_usd, routed_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                turn.session_key,
                turn.host,
                turn.original_model,
                turn.routed_model,
                turn.decision,
                turn.confidence,
                turn.estimated_saving_usd,
                turn.realized_cost_usd,
                turn.routed_at,
            ],
        )?;
        Ok(())
    }

    /// List recent routing turns ordered newest-first.
    ///
    /// # Errors
    /// Returns a [`StoreError`] on SQLite failure.
    pub fn list_routing_turns(&self, limit: usize) -> Result<Vec<RoutingTurnRecord>, StoreError> {
        let limit_i64 = i64::try_from(limit).unwrap_or(i64::MAX);
        let mut stmt = self.conn.prepare(
            "SELECT session_key, host, original_model, routed_model, decision,
                    confidence, estimated_saving_usd, realized_cost_usd, routed_at
             FROM routing_turns
             ORDER BY routed_at DESC, id DESC
             LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit_i64], |row| {
            Ok(RoutingTurnRecord {
                session_key: row.get(0)?,
                host: row.get(1)?,
                original_model: row.get(2)?,
                routed_model: row.get(3)?,
                decision: row.get(4)?,
                confidence: row.get(5)?,
                estimated_saving_usd: row.get(6)?,
                realized_cost_usd: row.get(7)?,
                routed_at: row.get(8)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    /// Compute aggregate routed-turn counts, net estimated savings, and realized cost.
    ///
    /// # Errors
    /// Returns a [`StoreError`] on SQLite failure.
    pub fn routing_totals(&self) -> Result<RoutingTotals, StoreError> {
        let (total_turns, routed_turns, net_estimated_saving_usd, total_realized_cost_usd): (
            i64,
            i64,
            f64,
            f64,
        ) = self.conn.query_row(
            "SELECT
                COUNT(*),
                COALESCE(SUM(CASE WHEN routed_model != original_model THEN 1 ELSE 0 END), 0),
                COALESCE(SUM(estimated_saving_usd), 0.0),
                COALESCE(SUM(COALESCE(realized_cost_usd, 0.0)), 0.0)
             FROM routing_turns",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )?;
        Ok(RoutingTotals {
            total_turns: u64::try_from(total_turns.max(0)).unwrap_or(0),
            routed_turns: u64::try_from(routed_turns.max(0)).unwrap_or(0),
            net_estimated_saving_usd,
            total_realized_cost_usd,
        })
    }
}
