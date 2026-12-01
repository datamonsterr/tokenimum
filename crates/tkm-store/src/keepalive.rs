//! Keep-alive session state and ping ledger persistence.

use rusqlite::params;

use crate::{Store, StoreError};

/// Per-session keep-alive status recorded by the proxy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeepaliveSessionRecord {
    /// Conversation/session key.
    pub session_key: String,
    /// Harness name (for example `claude`).
    pub host: String,
    /// Detected login kind (`api_key`, `oauth_bearer`, `unknown`).
    pub login_kind: String,
    /// Current state (`active`, `refused`, `skipped`, `idle_limit`, `spend_bound`, `ended`, `stopped`, `error`).
    pub status: String,
    /// Human-readable reason when refused, skipped, or stopped.
    pub reason: Option<String>,
    /// Cache TTL in seconds, when known.
    pub ttl_seconds: Option<i64>,
    /// Number of keep-alive pings sent for this session.
    pub pings: i64,
    /// Last real request time, Unix milliseconds.
    pub last_seen_at: i64,
    /// Last ping time, Unix milliseconds.
    pub last_ping_at: Option<i64>,
}

/// One recorded keep-alive ping in the ledger.
#[derive(Debug, Clone, PartialEq)]
pub struct KeepalivePingRecord {
    /// Conversation/session key.
    pub session_key: String,
    /// Harness name.
    pub host: String,
    /// Model identifier.
    pub model: String,
    /// Cache TTL in seconds.
    pub ttl_seconds: i64,
    /// Uncached input tokens billed by the ping.
    pub input_tokens: i64,
    /// Output tokens billed by the ping.
    pub output_tokens: i64,
    /// Cache-read tokens kept warm by the ping.
    pub cache_read_tokens: i64,
    /// Cache-write tokens billed by the ping.
    pub cache_write_tokens: i64,
    /// Priced cost of the ping in US dollars, or `None` if model pricing is unknown.
    pub cost_usd: Option<f64>,
    /// Potential single-rewrite saving in US dollars, or `None` if unknown.
    pub avoided_rewrite_usd: Option<f64>,
    /// Ping completion time, Unix milliseconds.
    pub pinged_at: i64,
}

/// One realized cache-rewrite saving recorded when an idle period resumes while still warm.
#[derive(Debug, Clone, PartialEq)]
pub struct KeepaliveSavingRecord {
    /// Conversation/session key.
    pub session_key: String,
    /// Harness name.
    pub host: String,
    /// Model identifier.
    pub model: String,
    /// Avoided cache-rewrite saving in US dollars (counted once per resumed idle period).
    pub avoided_rewrite_usd: f64,
    /// Realization time (when the resuming real request arrived), Unix milliseconds.
    pub realized_at: i64,
}

/// Aggregate keep-alive ledger totals.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct KeepaliveTotals {
    /// Total number of keep-alive pings recorded.
    pub pings: u64,
    /// Sum of known gross ping costs in US dollars.
    pub gross_cost_usd: f64,
    /// Number of pings whose model price was unknown.
    pub unknown_cost_pings: u64,
    /// Sum of realized cache-rewrite savings in US dollars (one per resumed idle period).
    pub realized_saving_usd: f64,
    /// Net saving (`realized_saving_usd - gross_cost_usd`) in US dollars.
    pub net_saving_usd: f64,
}

impl Store {
    /// Insert or update a keep-alive session status row.
    ///
    /// # Errors
    /// Returns a [`StoreError`] on SQLite failure.
    pub fn upsert_keepalive_session(
        &self,
        session: &KeepaliveSessionRecord,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO keepalive_sessions (
                session_key, host, login_kind, status, reason, ttl_seconds, pings, last_seen_at, last_ping_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
            ON CONFLICT(session_key) DO UPDATE SET
                host = excluded.host,
                login_kind = excluded.login_kind,
                status = excluded.status,
                reason = excluded.reason,
                ttl_seconds = excluded.ttl_seconds,
                pings = excluded.pings,
                last_seen_at = excluded.last_seen_at,
                last_ping_at = excluded.last_ping_at",
            params![
                session.session_key,
                session.host,
                session.login_kind,
                session.status,
                session.reason,
                session.ttl_seconds,
                session.pings,
                session.last_seen_at,
                session.last_ping_at,
            ],
        )?;
        Ok(())
    }

    /// List all recorded keep-alive sessions ordered by most recent activity first.
    ///
    /// # Errors
    /// Returns a [`StoreError`] on SQLite failure.
    pub fn list_keepalive_sessions(&self) -> Result<Vec<KeepaliveSessionRecord>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT session_key, host, login_kind, status, reason, ttl_seconds, pings, last_seen_at, last_ping_at
             FROM keepalive_sessions
             ORDER BY last_seen_at DESC, session_key ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(KeepaliveSessionRecord {
                session_key: row.get(0)?,
                host: row.get(1)?,
                login_kind: row.get(2)?,
                status: row.get(3)?,
                reason: row.get(4)?,
                ttl_seconds: row.get(5)?,
                pings: row.get(6)?,
                last_seen_at: row.get(7)?,
                last_ping_at: row.get(8)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    /// Record a completed keep-alive ping in the ledger.
    ///
    /// # Errors
    /// Returns a [`StoreError`] on SQLite failure.
    pub fn insert_keepalive_ping(&self, ping: &KeepalivePingRecord) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO keepalive_pings (
                session_key, host, model, ttl_seconds, input_tokens, output_tokens,
                cache_read_tokens, cache_write_tokens, cost_usd, avoided_rewrite_usd, pinged_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                ping.session_key,
                ping.host,
                ping.model,
                ping.ttl_seconds,
                ping.input_tokens,
                ping.output_tokens,
                ping.cache_read_tokens,
                ping.cache_write_tokens,
                ping.cost_usd,
                ping.avoided_rewrite_usd,
                ping.pinged_at,
            ],
        )?;
        Ok(())
    }

    /// Record one realized cache-rewrite saving when an idle period resumes while still warm.
    ///
    /// # Errors
    /// Returns a [`StoreError`] on SQLite failure.
    pub fn insert_keepalive_saving(
        &self,
        saving: &KeepaliveSavingRecord,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO keepalive_savings (
                session_key, host, model, avoided_rewrite_usd, realized_at
            ) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                saving.session_key,
                saving.host,
                saving.model,
                saving.avoided_rewrite_usd,
                saving.realized_at,
            ],
        )?;
        Ok(())
    }

    /// Compute aggregate keep-alive ping counts, gross costs, realized savings, and net savings.
    ///
    /// # Errors
    /// Returns a [`StoreError`] on SQLite failure.
    pub fn keepalive_totals(&self) -> Result<KeepaliveTotals, StoreError> {
        let (pings, gross_cost_usd, unknown_cost_pings): (i64, f64, i64) = self.conn.query_row(
            "SELECT
                COUNT(*),
                COALESCE(SUM(cost_usd), 0.0),
                COALESCE(SUM(CASE WHEN cost_usd IS NULL THEN 1 ELSE 0 END), 0)
             FROM keepalive_pings",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;
        let realized_saving_usd: f64 = self.conn.query_row(
            "SELECT COALESCE(SUM(avoided_rewrite_usd), 0.0) FROM keepalive_savings",
            [],
            |row| row.get(0),
        )?;
        Ok(KeepaliveTotals {
            pings: u64::try_from(pings.max(0)).unwrap_or(0),
            gross_cost_usd,
            unknown_cost_pings: u64::try_from(unknown_cost_pings.max(0)).unwrap_or(0),
            realized_saving_usd,
            net_saving_usd: realized_saving_usd - gross_cost_usd,
        })
    }
}
