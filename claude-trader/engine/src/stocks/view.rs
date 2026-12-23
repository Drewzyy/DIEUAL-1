//! What the page sees of the stock venue. Display data only, sent about once a second at most.

use super::ledger::ClosedTrade;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LaneView {
    pub id: String,
    pub name: String,
    pub evidence: String,
    pub enabled: bool,
    pub swing: bool,
    pub trades: u32,
    pub wins: u32,
    pub open: u32,
    pub pnl: f64,
    pub pnl_today: f64,
    /// Average net return per trade (fraction) and its 95% bootstrap range, when there are enough trades.
    pub avg_ret: Option<f64>,
    pub ci_low: Option<f64>,
    pub ci_high: Option<f64>,
    pub verdict: String,
    /// Whether and when the lane runs in extended hours, in plain words.
    pub ext_note: String,
    /// Live paper result per trade in basis points, also at other slippage levels.
    #[serde(default)]
    pub score: super::score::Score,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PosView {
    pub id: i64,
    pub lane: String,
    pub symbol: String,
    pub shares: f64,
    pub entry_px: f64,
    pub last_px: f64,
    pub stop: f64,
    pub target: Option<f64>,
    pub pnl: f64,
    pub entry_ms: i64,
    pub swing: bool,
    /// The last 90 one-minute bars of the held symbol, `[start ms, open, high, low, close]`, for the dashboard chart.
    #[serde(default)]
    pub bars: Vec<[f64; 5]>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct WatchView {
    pub symbol: String,
    pub price: f64,
    pub spread_bps: f64,
    pub rvol: Option<f64>,
    pub gap_pct: Option<f64>,
    pub vwap: Option<f64>,
    pub vwap_dist_pct: Option<f64>,
    pub rsi2: Option<f64>,
    pub ema9: Option<f64>,
    pub ema20: Option<f64>,
    pub atr_pct: Option<f64>,
    pub or5_high: Option<f64>,
    pub or5_low: Option<f64>,
    pub day_high: Option<f64>,
    pub in_play: bool,
    pub stale: bool,
    pub gapper: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct NewsView {
    pub id: String,
    pub ts: i64,
    pub source: String,
    pub headline: String,
    pub url: String,
    pub symbols: Vec<String>,
    pub score: f64,
    pub class: String,
    pub flags: Vec<String>,
    pub ret5: Option<f64>,
    pub ret15: Option<f64>,
    pub ret60: Option<f64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TwinView {
    pub lane: String,
    pub exit: String,
    pub trades: u32,
    pub avg_ret: f64,
}

/// A short summary of the pattern memory and Time Travel for the agent graph.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MemBrief {
    pub pattern_line: String,
    pub vote_active: bool,
    pub memory_ready: bool,
    pub tt_line: String,
    pub tt_running: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct StocksView {
    pub ts: i64,
    pub enabled: bool,
    pub crypto_enabled: bool,
    /// Always "paper" in this version.
    pub money: String,
    pub real_locked: String,
    pub keys_saved: bool,
    pub email_saved: bool,
    pub finnhub_saved: bool,
    pub connected: bool,
    pub status: String,
    pub session: String,
    /// The current session is a pre-market or after hours session that is being traded (extended hours on for it).
    pub extended_active: bool,
    /// Extended hours trading is switched on for at least one session.
    pub extended_on: bool,
    /// Minutes until the current extended session ends (pre-market ends at the open).
    pub extended_minutes_left: Option<i64>,
    pub minutes_to_close: Option<i64>,
    pub next_open_ms: Option<i64>,
    pub symbols: usize,
    pub cap: usize,
    pub cash: f64,
    pub unsettled: f64,
    pub equity: f64,
    pub start_cash: f64,
    pub unrealized: f64,
    pub pnl_today: f64,
    pub pnl_total: f64,
    pub trades_today: u32,
    pub trades_total: u32,
    pub open_count: u32,
    pub paper_unlimited: bool,
    /// "margin" or "cash".
    pub account: String,
    pub halted: bool,
    pub killed: bool,
    pub reviewed: u32,
    pub review_target: u32,
    pub lanes: Vec<LaneView>,
    pub positions: Vec<PosView>,
    pub watch: Vec<WatchView>,
    pub news: Vec<NewsView>,
    pub twins: Vec<TwinView>,
    pub recent: Vec<ClosedTrade>,
    pub mem: MemBrief,
    /// Random entries and buy and hold on the same days, filled in by the runtime from the stored bars.
    #[serde(default)]
    pub compare: super::control::Compare,
}
