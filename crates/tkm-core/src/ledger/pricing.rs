// Portions ported from microsoft/TokenEconomizer (tokeneconomizer/pricing.py, commit d0675a3),
// Copyright (c) Microsoft Corporation, licensed under the Apache License, Version 2.0.
use super::valid_cost;
use crate::model::{Session, Usage};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
/// Prices in US dollars per million tokens. Missing cache rates use TokenEconomizer model-specific multipliers. An unknown
/// model with missing cache rates cannot be priced.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Price {
    /// Fresh input rate.
    pub input: f64,
    /// Output rate.
    pub output: f64,
    /// Cache-read rate, if explicitly specified.
    pub cache_read: Option<f64>,
    /// Cache-write rate, if explicitly specified.
    pub cache_write: Option<f64>,
}
/// Price table keyed by exact billed model ID under a `[models]` TOML table.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PriceTable {
    /// Model-specific prices.
    pub models: BTreeMap<String, Price>,
}
/// Invalid pricing TOML or an invalid rate.
#[derive(Debug, thiserror::Error)]
pub enum PriceError {
    /// TOML syntax or schema error.
    #[error("invalid pricing TOML: {0}")]
    Parse(#[from] toml::de::Error),
    /// A model rate is negative or non-finite.
    #[error("invalid price for model {0}")]
    InvalidRate(String),
}

impl Price {
    fn valid(&self) -> bool {
        valid_cost(self.input)
            && valid_cost(self.output)
            && self.cache_read.is_none_or(valid_cost)
            && self.cache_write.is_none_or(valid_cost)
    }
}
impl PriceTable {
    /// Parse prices from supplied TOML text.
    ///
    /// # Errors
    /// Returns a parsing error for invalid TOML or a mismatched schema.
    pub fn parse(text: &str) -> Result<Self, PriceError> {
        let table: Self = toml::from_str(text)?;
        for (model, price) in &table.models {
            if !price.valid() {
                return Err(PriceError::InvalidRate(model.clone()));
            }
        }
        Ok(table)
    }
    /// Price a usage breakdown, returning `None` for an unknown model.
    #[must_use]
    #[allow(clippy::cast_precision_loss)]
    pub fn price_usage(&self, model: &str, u: Usage) -> Option<f64> {
        let p = self.lookup(model)?;
        if !p.valid() {
            return None;
        }
        let ratios = cache_ratios(model);
        let read = if u.cache_read == 0 {
            0.0
        } else {
            p.cache_read.or_else(|| ratios.map(|r| p.input * r.0))?
        };
        let write = if u.cache_write == 0 {
            0.0
        } else {
            p.cache_write.or_else(|| ratios.map(|r| p.input * r.1))?
        };
        let cost = (u.input as f64 * p.input
            + u.output as f64 * p.output
            + u.cache_read as f64 * read
            + u.cache_write as f64 * write)
            / 1_000_000.0;
        valid_cost(cost).then_some(cost)
    }
    /// Avoided cache-rewrite saving in US dollars for keeping `cache_read_tokens` warm.
    ///
    /// Equals `(cache_write_cost - cache_read_cost)` for those tokens, where `ttl_1h` uses
    /// Anthropic's 2.0x base-input write multiplier and 5m uses the model's `cache_write`
    /// rate (default 1.25x base input). Returns `None` if the model or rates are unknown.
    #[must_use]
    #[allow(clippy::cast_precision_loss)]
    pub fn cache_rewrite_saving(
        &self,
        model: &str,
        cache_read_tokens: u64,
        ttl_1h: bool,
    ) -> Option<f64> {
        let p = self.lookup(model)?;
        if !p.valid() {
            return None;
        }
        if cache_read_tokens == 0 {
            return Some(0.0);
        }
        let ratios = cache_ratios(model);
        let read = p.cache_read.or_else(|| ratios.map(|r| p.input * r.0))?;
        let write = if ttl_1h {
            p.input * 2.0
        } else {
            p.cache_write.or_else(|| ratios.map(|r| p.input * r.1))?
        };
        let saving = (cache_read_tokens as f64 * (write - read)).max(0.0) / 1_000_000.0;
        valid_cost(saving).then_some(saving)
    }
    /// Returns whether `model` has valid input, output, and cache read/write rates.
    #[must_use]
    pub fn has_cache_price(&self, model: &str) -> bool {
        let Some(p) = self.lookup(model) else {
            return false;
        };
        if !p.valid() {
            return false;
        }
        let ratios = cache_ratios(model);
        let has_read = p.cache_read.is_some() || ratios.is_some();
        let has_write = p.cache_write.is_some() || ratios.is_some();
        has_read && has_write
    }
    /// Resolve a harness model ID to a price: the exact key, then a unique key with the same
    /// final path segment, then a unique price among keys with the same canonical name (see
    /// [`canonical_model`]). Variant keys such as `:batch` never match a harness ID.
    fn lookup(&self, model: &str) -> Option<&Price> {
        if let Some(price) = self.models.get(model) {
            return Some(price);
        }
        let mut tails = self
            .models
            .iter()
            .filter(|(id, _)| id.rsplit('/').next() == Some(model));
        if let Some((_, price)) = tails.next() {
            return tails.next().is_none().then_some(price);
        }
        let wanted = canonical_model(model)?;
        let candidates: Vec<(&str, &Price)> = self
            .models
            .iter()
            .filter(|(id, _)| {
                !id.contains(':') && canonical_model(id).as_deref() == Some(wanted.as_str())
            })
            .map(|(id, price)| (id.as_str(), price))
            .collect();
        unique_price(candidates.iter().copied()).or_else(|| {
            // Several prices: the undated alias key beats dated snapshot keys.
            unique_price(
                candidates
                    .iter()
                    .copied()
                    .filter(|(id, _)| !has_date_suffix(id)),
            )
        })
    }
    /// Price a session. The caller supplies a session model when aggregate usage lacks
    /// per-model data; an unknown or absent model yields `None`.
    #[must_use]
    pub fn price_session(&self, session: &Session, model: Option<&str>) -> Option<f64> {
        if session.usage_by_model.is_empty() {
            if session.usage == Usage::default() {
                // No tokens were billed, so no model is needed to know the cost.
                return Some(0.0);
            }
            self.price_usage(model?, session.usage)
        } else {
            let attributed = session
                .usage_by_model
                .values()
                .copied()
                .fold(Usage::default(), Usage::add);
            if attributed != session.usage {
                return None;
            }
            session
                .usage_by_model
                .iter()
                // Claude Code logs locally generated messages as `<synthetic>` with no usage.
                .filter(|(id, usage)| {
                    !(id.as_str() == "<synthetic>" && **usage == Usage::default())
                })
                .try_fold(0.0, |sum, (id, usage)| {
                    let total = sum + self.price_usage(id, *usage)?;
                    valid_cost(total).then_some(total)
                })
        }
    }
}

/// The single price all entries agree on, or `None` for no entries or conflicting prices.
fn unique_price<'a>(mut entries: impl Iterator<Item = (&'a str, &'a Price)>) -> Option<&'a Price> {
    let (_, first) = entries.next()?;
    entries.all(|(_, price)| price == first).then_some(first)
}

/// Whether a key ends in a `-YYYYMMDD` snapshot date (before any `[`/`@` suffix).
fn has_date_suffix(id: &str) -> bool {
    let tail = id.rsplit('/').next().unwrap_or(id);
    let tail = tail.split(['[', '@']).next().unwrap_or(tail);
    tail.rsplit_once('-')
        .is_some_and(|(_, date)| date.len() == 8 && date.bytes().all(|b| b.is_ascii_digit()))
}

/// Canonical model name shared by harness IDs and price-table keys: lowercase, without a
/// provider prefix, a `[context]` or `@date` suffix, a trailing `-YYYYMMDD` date, with dashes
/// between version digits read as dots. `claude-opus-5-5-20260921[1m]` and
/// `anthropic/claude-opus-5.5` both become `claude-opus-5.5`.
#[must_use]
fn canonical_model(model: &str) -> Option<String> {
    let id = model.trim().to_ascii_lowercase();
    let mut tail = id.rsplit('/').next()?;
    if let Some(cut) = tail.find(['[', '@']) {
        tail = &tail[..cut];
    }
    if let Some((head, date)) = tail.rsplit_once('-')
        && date.len() == 8
        && date.bytes().all(|b| b.is_ascii_digit())
    {
        tail = head;
    }
    let bytes = tail.as_bytes();
    let canonical: String = tail
        .char_indices()
        .map(|(i, c)| {
            let between_digits = i > 0
                && bytes[i - 1].is_ascii_digit()
                && bytes.get(i + 1).is_some_and(u8::is_ascii_digit);
            if c == '-' && between_digits { '.' } else { c }
        })
        .collect();
    (!canonical.is_empty()).then_some(canonical)
}

// Ratios from TokenEconomizer's exact billed-model price snapshot.
fn cache_ratios(model: &str) -> Option<(f64, f64)> {
    let id = model.to_ascii_lowercase();
    let tail = id.rsplit('/').next()?;
    if tail.contains("claude") {
        return Some((0.1, 1.25));
    }
    match tail {
        "gpt-5.6-sol" | "gpt-5.6-luna" => Some((0.1, 1.25)),
        "gpt-5.6-terra" => Some((0.1, 1.248)),
        "gpt-5.3-codex" => Some((0.0971, 0.0)),
        "gemini-2.5-pro" => Some((0.096, 0.0)),
        "gpt-5-mini" => Some((0.08, 0.0)),
        "gpt-5.4-mini" | "mai-code-1-flash-picker" => Some((0.0933, 0.0)),
        "gemini-3-flash-preview"
        | "gemini-3.1-pro-preview"
        | "gemini-3.5-flash"
        | "gemini-3.6-flash"
        | "gpt-5.4"
        | "gpt-5.5" => Some((0.1, 0.0)),
        "gpt-5" | "gpt-5.1" | "gpt-5-codex" | "gpt-5.1-codex" | "gpt-5.1-codex-max"
        | "gpt-5.2-codex" => Some((0.1, 1.0)),
        "codex-mini-latest" => Some((0.25, 1.0)),
        _ => None,
    }
}
