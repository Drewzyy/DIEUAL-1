//! Helius credit estimate and the adaptive throttle that keeps a day under a budget (paper and live alike: it only counts and advises).
//!
//! Costs follow Helius's published pricing as last read (2026-11): a standard RPC call is 1 credit, `getProgramAccounts` and the
//! DAS methods 10, and a WebSocket stream is metered by the data it carries (20 credits per MB here, plus 1 per connection). Helius
//! changes its pricing now and then and bills per account, so every number shown is an ESTIMATE made on this computer; the
//! authoritative figure is the usage page of the Helius dashboard.
//!
//! The throttle has three levels, recomputed every few seconds from the day so far:
//!   0 normal   - on track to stay under the daily budget
//!   1 saving   - on pace to pass the budget (or 80% of it is spent): slower polling, fewer lookups, quiet coins dropped sooner
//!   2 minimum  - the budget is spent: only exit reads for open positions and the cheapest feed; no new coin lookups
//! Exit reads for open positions are never switched off at any level. They get slower with the level (never slower than every 10 s),
//! with one exception: a coin whose own feed subscription is confirmed and silent may be read every 10 s, then every 20 s, once a long
//! run of such silent reads has never found a price the feed missed (`quiet_gap_ms`; a miss holds the normal gap for the rest of the day, a
//! failed read holds it for that coin until one succeeds).

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, AtomicU8, Ordering};
use std::sync::Mutex;

pub const DEFAULT_DAILY_BUDGET: f64 = 25_000.0;
pub const CREDITS_PER_MB: f64 = 20.0;
pub const CREDITS_PER_CONNECTION: f64 = 1.0;
/// Free plan: 1,000,000 credits a month, about 33,000 a day.
pub const FREE_PER_DAY: f64 = 1_000_000.0 / 30.0;
/// The kv key of the saved daily budget and of the saved running count.
pub const BUDGET_KEY: &str = "helius.dailyBudget";
pub const USAGE_KEY: &str = "helius.usage";

/// Estimated credits for one JSON-RPC call (Helius pricing as last read; see the module note).
pub fn method_credits(method: &str) -> f64 {
    match method {
        "getProgramAccounts" => 10.0,
        m if m.starts_with("getAsset") || m == "searchAssets" || m == "getTokenAccounts" => 10.0,
        _ => 1.0,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Normal = 0,
    Saving = 1,
    Minimum = 2,
}

#[derive(Default)]
struct Inner {
    day: i64,
    calls: u64,
    rpc_credits: f64,
    ws_bytes: u64,
    connects: u64,
    by_method: HashMap<String, (u64, f64)>,
}

#[derive(Debug, Clone, Default)]
pub struct Today {
    pub calls: u64,
    pub rpc_credits: f64,
    pub ws_mb: f64,
    pub ws_credits: f64,
    pub connects: u64,
    pub total: f64,
    /// (method, calls, credits) biggest first
    pub by_method: Vec<(String, u64, f64)>,
}

pub struct CreditMeter {
    inner: Mutex<Inner>,
    budget_milli: AtomicU64,
    level: AtomicU8,
}

impl Default for CreditMeter {
    fn default() -> Self {
        CreditMeter { inner: Mutex::new(Inner::default()), budget_milli: AtomicU64::new((DEFAULT_DAILY_BUDGET * 1000.0) as u64), level: AtomicU8::new(0) }
    }
}

impl CreditMeter {
    fn roll(g: &mut Inner, now: i64) {
        let d = crate::timefmt::local_day_start(now);
        if g.day != d {
            *g = Inner { day: d, ..Default::default() };
        }
    }
    pub fn add_call(&self, method: &str, now: i64) {
        let mut g = self.inner.lock().unwrap();
        Self::roll(&mut g, now);
        let c = method_credits(method);
        g.calls += 1;
        g.rpc_credits += c;
        let e = g.by_method.entry(method.to_string()).or_default();
        e.0 += 1;
        e.1 += c;
    }
    pub fn add_ws_bytes(&self, n: u64, now: i64) {
        let mut g = self.inner.lock().unwrap();
        Self::roll(&mut g, now);
        g.ws_bytes += n;
    }
    pub fn add_connect(&self, now: i64) {
        let mut g = self.inner.lock().unwrap();
        Self::roll(&mut g, now);
        g.connects += 1;
    }
    pub fn today(&self, now: i64) -> Today {
        let mut g = self.inner.lock().unwrap();
        Self::roll(&mut g, now);
        let ws_mb = g.ws_bytes as f64 / 1e6;
        let ws_credits = ws_mb * CREDITS_PER_MB + g.connects as f64 * CREDITS_PER_CONNECTION;
        let mut by: Vec<(String, u64, f64)> = g.by_method.iter().map(|(k, v)| (k.clone(), v.0, v.1)).collect();
        by.sort_by(|a, b| b.2.total_cmp(&a.2).then_with(|| a.0.cmp(&b.0)));
        Today { calls: g.calls, rpc_credits: g.rpc_credits, ws_mb, ws_credits, connects: g.connects, total: g.rpc_credits + ws_credits, by_method: by }
    }
    pub fn budget(&self) -> f64 {
        self.budget_milli.load(Ordering::Relaxed) as f64 / 1000.0
    }
    pub fn set_budget(&self, credits: f64) {
        self.budget_milli.store((credits.clamp(1_000.0, 10_000_000.0) * 1000.0) as u64, Ordering::Relaxed);
    }
    /// The level last computed by `refresh`.
    pub fn level(&self) -> Level {
        match self.level.load(Ordering::Relaxed) {
            0 => Level::Normal,
            1 => Level::Saving,
            _ => Level::Minimum,
        }
    }
    /// Recompute the level from the day so far. Called every few seconds by the engine.
    pub fn refresh(&self, now: i64) -> Level {
        let t = self.today(now);
        let l = level_for(t.total, self.budget(), now - crate::timefmt::local_day_start(now));
        self.level.store(l as u8, Ordering::Relaxed);
        l
    }
    /// The running count, to survive a restart (written to the database every half minute).
    pub fn save_json(&self, now: i64) -> String {
        let mut g = self.inner.lock().unwrap();
        Self::roll(&mut g, now);
        serde_json::json!({ "day": g.day, "calls": g.calls, "rpc": g.rpc_credits, "wsBytes": g.ws_bytes, "connects": g.connects }).to_string()
    }
    pub fn load_json(&self, s: &str, now: i64) {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(s) else { return };
        let mut g = self.inner.lock().unwrap();
        Self::roll(&mut g, now);
        if v["day"].as_i64() == Some(g.day) {
            g.calls = v["calls"].as_u64().unwrap_or(0);
            g.rpc_credits = v["rpc"].as_f64().unwrap_or(0.0);
            g.ws_bytes = v["wsBytes"].as_u64().unwrap_or(0);
            g.connects = v["connects"].as_u64().unwrap_or(0);
        }
    }
}

/// The level for `used` credits `since_midnight_ms` into the day. Pure, for tests.
pub fn level_for(used: f64, budget: f64, since_midnight_ms: i64) -> Level {
    if budget <= 0.0 {
        return Level::Normal;
    }
    if used >= budget {
        return Level::Minimum;
    }
    if used >= budget * 0.8 {
        return Level::Saving;
    }
    // the pace so far, judged only once there is half an hour of the day behind it (a first burst on start-up proves nothing)
    let elapsed = since_midnight_ms.max(0) as f64;
    if elapsed >= 1_800_000.0 && used / elapsed * 86_400_000.0 > budget * 1.1 {
        return Level::Saving;
    }
    Level::Normal
}

/// How often (ms) a position's curve is read from the node when no trade event has arrived to give the price. Open positions are
/// never left unread: even at the minimum level this is 10 s.
pub fn poll_gap_ms(level: Level, critical: bool) -> i64 {
    match (level, critical) {
        (Level::Normal, true) => 2_000,
        (Level::Normal, false) => 4_000,
        (Level::Saving, true) => 3_000,
        (Level::Saving, false) => 6_000,
        (Level::Minimum, true) => 5_000,
        (Level::Minimum, false) => 10_000,
    }
}

/// Silent reads in a row with no price the feed had missed, before the quiet gap becomes 10 s and then 20 s.
pub const QUIET_STEP1_AFTER: u32 = 30;
pub const QUIET_STEP2_AFTER: u32 = 100;

/// The gap for a coin whose silence can be trusted (see `Trader::quiet_eligible`): the normal gap until enough clean silent reads.
pub fn quiet_gap_ms(level: Level, critical: bool, clean_reads: u32) -> i64 {
    let base = poll_gap_ms(level, critical);
    match clean_reads {
        n if n >= QUIET_STEP2_AFTER => base.max(20_000),
        n if n >= QUIET_STEP1_AFTER => base.max(10_000),
        _ => base,
    }
}

/// A trade event newer than this is the price: the position needs no node read at all.
pub const FRESH_TRADE_MS: i64 = 5_000;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn costs_follow_the_published_table() {
        assert_eq!(method_credits("getAccountInfo"), 1.0);
        assert_eq!(method_credits("getProgramAccounts"), 10.0);
    }

    #[test]
    fn the_meter_counts_rpc_and_stream_credits_and_starts_a_new_day() {
        let m = CreditMeter::default();
        let now = 1_800_000_000_000;
        for _ in 0..10 {
            m.add_call("getAccountInfo", now);
        }
        m.add_call("getProgramAccounts", now);
        m.add_ws_bytes(2_000_000, now);
        m.add_connect(now);
        let t = m.today(now);
        assert_eq!(t.calls, 11);
        assert!((t.rpc_credits - 20.0).abs() < 1e-9);
        assert!((t.ws_credits - 41.0).abs() < 1e-9, "{}", t.ws_credits);
        assert!((t.total - 61.0).abs() < 1e-9);
        assert_eq!((t.by_method[0].0.as_str(), t.by_method[1].0.as_str()), ("getAccountInfo", "getProgramAccounts"), "equal cost: by name");
        // saved and restored the same day, forgotten the next day
        let s = m.save_json(now);
        let m2 = CreditMeter::default();
        m2.load_json(&s, now + 1000);
        assert!((m2.today(now + 1000).total - 61.0).abs() < 1e-9);
        let m3 = CreditMeter::default();
        m3.load_json(&s, now + 2 * 86_400_000);
        assert_eq!(m3.today(now + 2 * 86_400_000).total, 0.0);
    }

    #[test]
    fn the_levels_follow_the_budget_and_the_pace() {
        let h = 3_600_000i64;
        assert_eq!(level_for(1_000.0, 25_000.0, h), Level::Normal);
        assert_eq!(level_for(25_000.0, 25_000.0, 20 * h), Level::Minimum);
        assert_eq!(level_for(20_000.0, 25_000.0, 20 * h), Level::Saving);
        // 5,000 credits in 2 hours is 60,000 a day: too fast
        assert_eq!(level_for(5_000.0, 25_000.0, 2 * h), Level::Saving);
        // the same count in the first 10 minutes proves nothing
        assert_eq!(level_for(5_000.0, 25_000.0, h / 6), Level::Normal);
        // on pace for 20,000 a day is fine
        assert_eq!(level_for(1_700.0, 25_000.0, 2 * h), Level::Normal);
    }

    #[test]
    fn open_positions_are_always_read_at_least_every_ten_seconds() {
        for l in [Level::Normal, Level::Saving, Level::Minimum] {
            assert!(poll_gap_ms(l, true) <= 10_000 && poll_gap_ms(l, false) <= 10_000);
            assert!(poll_gap_ms(l, true) <= poll_gap_ms(l, false));
        }
    }
}
