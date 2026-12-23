//! Strategy lanes (SPEC 6d), PAPER ONLY. Pure entry rules: each function looks at a coin's trades up to `now_ms` and says
//! wait, reject for good, or enter. They hold no state of their own (the answer is recomputed from the trades), so the live
//! watcher (once a second) and the offline backtester (at every trade) run exactly the same code.
//!
//! Every number is a research starting value with thin or self-reported evidence (SPEC 6d lists source and evidence level per lane).
//! The lanes exist to be measured side by side, not because anyone showed they make money.

use crate::config::{Breakout, EarlyCrowd, GradConfirm, SecondWave};
use crate::curve::{Curve, GRADUATION_REAL_SOL};
use crate::pump::{Trade, SUPPLY_TOKENS};
use serde::Serialize;
use std::collections::HashSet;

#[derive(Debug, Clone, PartialEq)]
pub enum Verdict {
    /// Not yet. The text says what is missing (for the closest-miss note).
    Wait(String),
    /// Never for this coin.
    Reject(String),
    /// Enter now. The text is the plain reason.
    Enter(String),
}

impl Verdict {
    pub fn is_enter(&self) -> bool {
        matches!(self, Verdict::Enter(_))
    }
}

/// What a lane knows about the coin besides its trades.
#[derive(Debug, Clone, Default)]
pub struct CoinInfo<'a> {
    /// When the coin was created (our receive time, ms).
    pub t0: i64,
    pub creator: &'a str,
    /// Price right after the launch (SOL per token), from the create message.
    pub launch_price: f64,
    /// Creation-slot trades read from the chain (may be empty when nobody else traded in that slot).
    pub launch_trades: &'a [Trade],
    pub create_slot: Option<u64>,
    pub has_telegram: bool,
    /// Plain reason when the creator has a bad record (blacklist, serial dead launcher), else None.
    pub creator_bad: Option<&'a str>,
    /// Tokens the creator bought at launch (from the create message).
    pub creator_initial_tokens: f64,
    /// X community score of the coin and the running bar (median plus spread). None = unknown, which never passes.
    pub x_score: Option<f64>,
    pub x_bar: Option<f64>,
    /// Share of the supply held by the biggest holder that is not the curve. None = not measured.
    pub top_holder_pct: Option<f64>,
    /// X Monitor: the coin links an X community, and the bio or recent posts tie it to the coin. None = unknown, which never passes.
    pub x_community: Option<bool>,
    pub ca_confirmed: Option<bool>,
    /// Share of the supply held by launch-group insiders (None = not measured).
    pub insiders_pct: Option<f64>,
    /// The SOL price in USD the app holds (0 = unknown: 150 is used) and the fee rate per side in percent (0 = 1.25).
    pub sol_usd: f64,
    pub fee_pct: f64,
    /// The coin's place in a narrative (None = no meta known: the meta lanes wait).
    pub meta: Option<crate::meta::MetaCtx>,
    /// Launch metadata and proven creator boost points (SPEC 6g, at most 8 plus 6). A lane's buyer-count bar is lowered by that many percent.
    pub boost_pts: f64,
    /// A followed X account has named this coin (SPEC 4e-2): the x-thesis lane waits for it, None = nobody did.
    pub thesis: Option<crate::xmon::thesis::ThesisCtx>,
}

fn progress_pct(real_sol: f64) -> f64 {
    real_sol / GRADUATION_REAL_SOL * 100.0
}

fn latest(trades: &[Trade]) -> Option<&Trade> {
    trades.iter().max_by_key(|t| (t.slot, t.recv_ms))
}

fn creator_sold(trades: &[Trade], creator: &str) -> bool {
    trades.iter().any(|t| !t.is_buy && t.user == creator)
}

// ------------------------------------------------------------------ grad-confirm (S1)

/// Curve progress crosses `entryPct`, then holds at or above it for `holdSecs` without ever falling below
/// `max(line - abandonDropPts, abandonFloorPct)` (that abandons the coin for good). A dip under the line that stays above the abandon
/// level restarts the clock. Buys only while progress is at most `maxAbovePts` above the line. Source: nathen-long/pumpfun-graduation-lab
/// (README, self-reported: coins that held 50% for 60 s graduated 76% of the time, n=143; dropped under 30% within 60 s: 4%).
pub fn grad_confirm(g: &GradConfirm, trades: &[Trade], c: &CoinInfo, now_ms: i64) -> Verdict {
    let age = (now_ms - c.t0) as f64 / 1000.0;
    if age < g.min_age_secs as f64 {
        return Verdict::Wait("coin too young".into());
    }
    if creator_sold(trades, c.creator) {
        return Verdict::Reject("the creator has sold".into());
    }
    let mut s: Vec<(i64, f64)> = trades.iter().filter(|t| t.recv_ms <= now_ms && t.real_sol >= 0.0).map(|t| (t.recv_ms, progress_pct(t.real_sol))).collect();
    s.sort_by_key(|x| x.0);
    let abandon_below = (g.entry_pct - g.abandon_drop_pts).max(g.abandon_floor_pct);
    let mut ever = false;
    let mut since: Option<i64> = None;
    for (t, p) in &s {
        if *p >= 100.0 {
            return Verdict::Reject("the curve is complete".into());
        }
        if *p >= g.entry_pct {
            ever = true;
            if since.is_none() {
                since = Some(*t);
            }
        } else if ever {
            if *p < abandon_below {
                return Verdict::Reject(format!("progress fell to {p:.0}% after crossing {:.0}% (fake breakout)", g.entry_pct));
            }
            since = None; // dipped under the line: the clock restarts at the next crossing
        }
    }
    let Some(last) = s.last().map(|x| x.1) else { return Verdict::Wait("no trades".into()) };
    let Some(start) = since else {
        return Verdict::Wait(format!("progress {last:.0}% (needs {:.0}%)", g.entry_pct));
    };
    if (now_ms - start) < g.hold_secs as i64 * 1000 {
        return Verdict::Wait(format!("holding above {:.0}% for {:.0} s of {} s", g.entry_pct, (now_ms - start) as f64 / 1000.0, g.hold_secs));
    }
    if last > g.entry_pct + g.max_above_pts {
        return Verdict::Reject(format!("progress {last:.0}% is already more than {:.0} points above the line", g.max_above_pts));
    }
    Verdict::Enter(format!("progress {last:.0}% held above {:.0}% for {} s", g.entry_pct, g.hold_secs))
}

// ------------------------------------------------------------------ early-crowd (S1, S2, S5)

/// Wallets (other than the creator) that traded in the coin's creation slot, and the share of supply the buyers among them hold.
/// None when the creation slot is unknown (not measured).
pub fn block0(trades: &[Trade], c: &CoinInfo) -> Option<(u32, f64)> {
    let slot = c.create_slot?;
    let mut wallets: HashSet<&str> = HashSet::new();
    let mut tokens = 0.0;
    let mut seen: HashSet<&str> = HashSet::new();
    for t in c.launch_trades.iter().chain(trades.iter().filter(|t| t.slot == slot)) {
        if t.user == c.creator || !seen.insert(t.signature.as_str()) {
            continue;
        }
        wallets.insert(t.user.as_str());
        if t.is_buy {
            tokens += t.tokens;
        }
    }
    Some((wallets.len() as u32, tokens / SUPPLY_TOKENS * 100.0))
}

/// Distinct wallets other than the creator that traded within the first `secs` seconds.
pub fn traders_in_first(trades: &[Trade], c: &CoinInfo, secs: u32) -> u32 {
    let until = c.t0 + secs as i64 * 1000;
    trades.iter().filter(|t| t.recv_ms <= until && t.user != c.creator).map(|t| t.user.as_str()).collect::<HashSet<_>>().len() as u32
}

/// Decide once, when the coin is `decisionSecs` old (a 30 s window after that, then it is too late). Source: mahad1z/memecoin-survival
/// (21 or more distinct traders in the first 5 minutes: median life 18 h against 40 min), quantbloc and bitquery write-ups on the
/// creation block (20 or more other wallets there: 74.6% rugged; over half the supply bought in block 0: creator-funded).
pub fn early_crowd(x: &EarlyCrowd, trades: &[Trade], c: &CoinInfo, now_ms: i64) -> Verdict {
    let age = (now_ms - c.t0) as f64 / 1000.0;
    if age < x.decision_secs as f64 {
        return Verdict::Wait(format!("decides at {} s", x.decision_secs));
    }
    if age > x.decision_secs as f64 + 30.0 {
        return Verdict::Reject("the decision moment has passed".into());
    }
    if let Some(why) = c.creator_bad {
        return Verdict::Reject(format!("creator reputation: {why}"));
    }
    if creator_sold(trades, c.creator) {
        return Verdict::Reject("the creator has sold".into());
    }
    let seen = trades;
    let traders = traders_in_first(&seen, c, x.decision_secs);
    let need = crate::launch_boost::relieve(x.min_traders.saturating_sub(if c.has_telegram { x.telegram_bonus_traders } else { 0 }), c.boost_pts);
    if traders < need {
        return Verdict::Reject(format!("{traders} traders in the first {} s (needs {need})", x.decision_secs));
    }
    let Some((wallets, supply)) = block0(&seen, c) else {
        return Verdict::Reject("creation block not measured".into());
    };
    if wallets >= x.max_block0_wallets {
        return Verdict::Reject(format!("{wallets} other wallets in the creation block (limit under {})", x.max_block0_wallets));
    }
    if supply >= x.max_block0_supply_pct {
        return Verdict::Reject(format!("{supply:.0}% of the supply bought in the creation block (limit under {:.0}%)", x.max_block0_supply_pct));
    }
    let (Some(last), peak) = (latest(&seen), seen.iter().map(|t| t.price()).fold(0.0, f64::max)) else { return Verdict::Reject("no trades".into()) };
    if peak > 0.0 && last.price() > 0.0 && (1.0 - last.price() / peak) * 100.0 >= x.max_drop_from_peak_pct {
        return Verdict::Reject(format!("already {:.0}% below its peak", (1.0 - last.price() / peak) * 100.0));
    }
    if progress_pct(last.real_sol) >= 90.0 {
        return Verdict::Reject("already at the graduation line".into());
    }
    Verdict::Enter(format!("{traders} traders in {} s{}, {wallets} other wallets and {supply:.0}% of supply in the creation block", x.decision_secs, if c.has_telegram { " (Telegram link bonus)" } else { "" }))
}

// ------------------------------------------------------------------ breakout (S8)

/// The highest price of the lookback window before the latest trade: `lookbackSlots` slots when slots are known, else the last
/// `lookbackSecsFallback` seconds. Returns (high, trades in the window).
pub fn prior_high(b: &Breakout, trades: &[Trade], now_ms: i64) -> (f64, usize) {
    let Some(last) = latest(trades) else { return (0.0, 0) };
    let prior: Vec<&Trade> = if last.slot > 0 {
        trades.iter().filter(|t| t.slot > 0 && t.slot < last.slot && t.slot + b.lookback_slots >= last.slot).collect()
    } else {
        trades.iter().filter(|t| t.recv_ms < last.recv_ms && now_ms - t.recv_ms <= b.lookback_secs_fallback as i64 * 1000).collect()
    };
    (prior.iter().map(|t| t.price()).fold(0.0, f64::max), prior.len())
}

/// Real SOL at least `minRealSol`, and the latest trade is a buy that prices the coin `breakoutPct` above its high of the last
/// `lookbackSlots` slots. Source: the Fajargh "second-wave ride" write-up (self-reported +0.207 SOL on 58 trips, window dependent).
pub fn breakout(b: &Breakout, trades: &[Trade], c: &CoinInfo, now_ms: i64) -> Verdict {
    let age = (now_ms - c.t0) as f64 / 1000.0;
    if age < b.min_age_secs as f64 {
        return Verdict::Wait("coin too young".into());
    }
    let seen = trades;
    let Some(last) = latest(&seen) else { return Verdict::Wait("no trades".into()) };
    if creator_sold(&seen, c.creator) {
        return Verdict::Reject("the creator has sold".into());
    }
    if last.real_sol < b.min_real_sol {
        return Verdict::Wait(format!("{:.1} SOL in the curve (needs {})", last.real_sol, b.min_real_sol));
    }
    if progress_pct(last.real_sol) >= 90.0 {
        return Verdict::Reject("already at the graduation line".into());
    }
    let (high, n) = prior_high(b, &seen, now_ms);
    if n < 3 || high <= 0.0 {
        return Verdict::Wait("not enough earlier trades to define a high".into());
    }
    if !last.is_buy {
        return Verdict::Wait("the latest trade is not a buy".into());
    }
    let up = (last.price() / high - 1.0) * 100.0;
    if up < b.breakout_pct {
        return Verdict::Wait(format!("{up:+.1}% against the window high (needs {:+.0}%)", b.breakout_pct));
    }
    Verdict::Enter(format!("{:.1} SOL in the curve and the price broke {up:.1}% above its {}-slot high", last.real_sol, b.lookback_slots))
}

// ------------------------------------------------------------------ second-wave (S6)

/// (peak price multiple of the launch price, how far the latest price sits under the peak in percent).
pub fn run_and_giveback(trades: &[Trade], c: &CoinInfo) -> (f64, f64) {
    let peak = trades.iter().map(|t| t.price()).fold(0.0, f64::max);
    let last = latest(trades).map(|t| t.price()).unwrap_or(0.0);
    let mult = if c.launch_price > 0.0 { peak / c.launch_price } else { 0.0 };
    let give = if peak > 0.0 && last > 0.0 { (1.0 - last / peak) * 100.0 } else { 0.0 };
    (mult, give)
}

/// Net buy flow (buys minus sells, SOL) and distinct buyers over the last `secs` seconds.
pub fn flow(trades: &[Trade], now_ms: i64, secs: u32) -> (f64, u32) {
    let from = now_ms - secs as i64 * 1000;
    let w: Vec<&Trade> = trades.iter().filter(|t| t.recv_ms > from && t.recv_ms <= now_ms).collect();
    let net: f64 = w.iter().map(|t| if t.is_buy { t.sol } else { -t.sol }).sum();
    let buyers = w.iter().filter(|t| t.is_buy).map(|t| t.user.as_str()).collect::<HashSet<_>>().len() as u32;
    (net, buyers)
}

/// The coin ran at least `minRunMultiple` times its launch price, then gave back more than `givebackPct` of its peak; enter when
/// buying comes back: net flow over `flowWindowSecs` above `minNetFlowSol` with at least `minBuyers` distinct buyers. Source: the
/// lopeprof-design "Arus Pulih" and bayu-okto "Ignition" repos (offline sims, self-reported; the Ignition authors say nothing they tried
/// was clearly positive).
pub fn second_wave(w: &SecondWave, trades: &[Trade], c: &CoinInfo, now_ms: i64) -> Verdict {
    let age = (now_ms - c.t0) as f64 / 1000.0;
    if age < w.min_age_secs as f64 {
        return Verdict::Wait("coin too young".into());
    }
    let seen = trades;
    let Some(last) = latest(&seen) else { return Verdict::Wait("no trades".into()) };
    if creator_sold(&seen, c.creator) {
        return Verdict::Reject("the creator has sold".into());
    }
    if progress_pct(last.real_sol) >= 90.0 {
        return Verdict::Reject("already at the graduation line".into());
    }
    let (mult, give) = run_and_giveback(&seen, c);
    if mult < w.min_run_multiple {
        return Verdict::Wait(format!("peaked at {mult:.1}x its launch price (needs {}x)", w.min_run_multiple));
    }
    if give <= w.giveback_pct {
        return Verdict::Wait(format!("gave back {give:.0}% of its peak (needs over {:.0}%)", w.giveback_pct));
    }
    let (net, buyers) = flow(&seen, now_ms, w.flow_window_secs);
    let need_buyers = crate::launch_boost::relieve(w.min_buyers, c.boost_pts);
    if net <= w.min_net_flow_sol || buyers < need_buyers {
        return Verdict::Wait(format!("net flow {net:+.1} SOL and {buyers} buyers in {} s (needs over {} SOL and {need_buyers})", w.flow_window_secs, w.min_net_flow_sol));
    }
    Verdict::Enter(format!("ran {mult:.1}x, gave back {give:.0}%, now {net:+.1} SOL net flow from {buyers} buyers in {} s", w.flow_window_secs))
}

// ------------------------------------------------------------------ one entry point for the live watcher and the backtester

/// The lane's verdict for a coin. `trades` must be the trades known at `now_ms` (nothing newer): the live watcher passes its
/// snapshot, the backtester a slice cut at `now_ms`.
pub fn verdict_for(style: &str, st: &crate::config::Strategies, trades: &[Trade], c: &CoinInfo, now_ms: i64) -> Verdict {
    let v = verdict_core(style, st, trades, c, now_ms);
    if let Verdict::Enter(_) = &v {
        // the lane's options: the structure filter and the trader preset must pass too (SPEC 6e)
        if let Some(why) = crate::setups::entry_gate(style, st, trades, c, now_ms) {
            return Verdict::Wait(why);
        }
    }
    v
}

fn verdict_core(style: &str, st: &crate::config::Strategies, trades: &[Trade], c: &CoinInfo, now_ms: i64) -> Verdict {
    if style == st.grad_confirm.style {
        grad_confirm(&st.grad_confirm, trades, c, now_ms)
    } else if style == st.early_crowd.style {
        early_crowd(&st.early_crowd, trades, c, now_ms)
    } else if style == st.breakout.style {
        breakout(&st.breakout, trades, c, now_ms)
    } else if style == st.second_wave.style {
        second_wave(&st.second_wave, trades, c, now_ms)
    } else if st.is_control(style) {
        random_control(&st.random_control, trades, c, now_ms)
    } else if let Some(v) = crate::setups::verdict(style, st, trades, c, now_ms) {
        v
    } else {
        Verdict::Reject("not a strategy lane".into())
    }
}

// ------------------------------------------------------------------ the random-entry control

/// Two repeatable draws in [0, 1) from a coin's address.
pub(crate) fn mint_draws(mint: &str) -> (f64, f64) {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in mint.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100_0000_01b3);
    }
    let mut r = crate::curve::Rng::new(h);
    (r.f64(), r.f64())
}

/// No rule at all: a fixed share of coins, each at its own random age. The shared safety checks still apply to it.
pub fn random_control(x: &crate::config::RandomControl, trades: &[Trade], c: &CoinInfo, now_ms: i64) -> Verdict {
    let Some(first) = trades.first() else { return Verdict::Wait("no trades".into()) };
    let (pick, when) = mint_draws(&first.mint);
    if pick * 100.0 >= x.sample_pct {
        return Verdict::Reject("not drawn for the random control".into());
    }
    let target = x.min_age_secs as f64 + when * x.max_age_secs.saturating_sub(x.min_age_secs) as f64;
    let age = (now_ms - c.t0) as f64 / 1000.0;
    if age < target {
        return Verdict::Wait(format!("random entry at {target:.0} s"));
    }
    if latest(trades).map(|t| progress_pct(t.real_sol) >= 100.0).unwrap_or(false) {
        return Verdict::Reject("the curve is complete".into());
    }
    Verdict::Enter(format!("random control entry at {age:.0} s"))
}

/// Why watching this coin for this lane should stop now (plain words), or None to keep watching. A coin is dropped after
/// `watchMaxMinutes`, or when it has been silent for `idleDropMinutes` (a silent coin has died). Early crowd decides at a fixed
/// moment, so silence before that moment does not end its watch.
pub fn watch_over(style: &str, st: &crate::config::Strategies, trades: &[Trade], t0: i64, now_ms: i64) -> Option<&'static str> {
    if now_ms - t0 > st.watch_max_minutes as i64 * 60_000 {
        return Some("watch time is over");
    }
    let last = trades.iter().map(|t| t.recv_ms).max().unwrap_or(t0);
    let silent = now_ms - last > st.idle_drop_minutes as i64 * 60_000;
    let waiting_for_decision = style == st.early_crowd.style && now_ms - t0 <= (st.early_crowd.decision_secs as i64 + 31) * 1000;
    if silent && !waiting_for_decision {
        return Some("the coin went quiet");
    }
    None
}

/// Moments that matter even when no trade arrives (the backtester only looks at moments with a new trade, plus these).
pub fn is_special_time(style: &str, st: &crate::config::Strategies, t0: i64, now_ms: i64) -> bool {
    let age = now_ms - t0;
    if style == st.early_crowd.style {
        age == st.early_crowd.decision_secs as i64 * 1000
    } else if style == st.breakout.style {
        age == st.breakout.min_age_secs as i64 * 1000
    } else if style == st.second_wave.style {
        age == st.second_wave.min_age_secs as i64 * 1000
    } else if style == st.grad_confirm.style {
        age % 5000 == 0 // the 60 s hold ends at a time no trade marks
    } else {
        crate::setups::is_special_time(style, st, t0, now_ms)
    }
}

// ------------------------------------------------------------------ fill drift

/// What a buy of `size_sol` would have paid per token at the signal (0 s), 1 s and 2.5 s later, fees left out so only the market move
/// shows. Research (S3, meme_traderv1) found latency flips results: this is the number to read next to a lane's P/L.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FillPrices {
    pub p0: f64,
    pub p1: f64,
    pub p25: f64,
}

pub const DRIFT_DELAYS_MS: [i64; 3] = [0, 1000, 2500];

pub fn avg_buy_price(curve: &Curve, size_sol: f64) -> Option<f64> {
    if !curve.valid() || size_sol <= 0.0 {
        return None;
    }
    let (tokens, _) = curve.buy(size_sol);
    if tokens > 0.0 { Some(size_sol / tokens) } else { None }
}

/// `curve_at(ms)` gives the curve as known at that time. Missing curve data at any of the three moments gives None.
pub fn fill_prices(curve_at: &dyn Fn(i64) -> Option<Curve>, signal_ms: i64, size_sol: f64) -> Option<FillPrices> {
    let p = |d: i64| curve_at(signal_ms + d).and_then(|c| avg_buy_price(&c, size_sol));
    Some(FillPrices { p0: p(0)?, p1: p(1000)?, p25: p(2500)? })
}

/// Percent the price moved against a buyer (positive = worse fill than at the signal).
pub fn drift_pct(p0: f64, p: f64) -> f64 {
    if p0 > 0.0 { (p / p0 - 1.0) * 100.0 } else { 0.0 }
}

// ------------------------------------------------------------------ features logged on every scored coin (S6-S9)

/// Numbers for future tuning, written for every coin that is scored. `smart_wallets` stays None until a wallet list exists.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LaneFeatures {
    pub age_secs: f64,
    pub real_sol: f64,
    pub progress_pct: f64,
    /// S6 second wave
    pub peak_multiple: f64,
    pub giveback_pct: f64,
    pub net_flow_30s_sol: f64,
    pub buyers_30s: u32,
    /// S8 breakout
    pub prior_high_price: f64,
    pub price_vs_high_pct: f64,
    pub high_window_trades: u32,
    /// S1/S2/S5
    pub traders_so_far: u32,
    pub block0_wallets: Option<u32>,
    pub block0_supply_pct: Option<f64>,
    /// S9 smart wallets: None = no wallet list is available in this app, so nothing was counted.
    pub smart_wallets: Option<u32>,
}

pub fn features(trades: &[Trade], c: &CoinInfo, now_ms: i64, b: &Breakout) -> LaneFeatures {
    let seen = trades;
    let last = latest(&seen);
    let (mult, give) = run_and_giveback(&seen, c);
    let (net, buyers) = flow(&seen, now_ms, 30);
    let (high, n) = prior_high(b, &seen, now_ms);
    let b0 = block0(&seen, c);
    LaneFeatures {
        age_secs: (now_ms - c.t0) as f64 / 1000.0,
        real_sol: last.map(|t| t.real_sol).unwrap_or(0.0),
        progress_pct: last.map(|t| progress_pct(t.real_sol)).unwrap_or(0.0),
        peak_multiple: (mult * 100.0).round() / 100.0,
        giveback_pct: (give * 10.0).round() / 10.0,
        net_flow_30s_sol: (net * 1000.0).round() / 1000.0,
        buyers_30s: buyers,
        prior_high_price: high,
        price_vs_high_pct: match (last, high > 0.0) {
            (Some(l), true) => ((l.price() / high - 1.0) * 1000.0).round() / 10.0,
            _ => 0.0,
        },
        high_window_trades: n as u32,
        traders_so_far: traders_in_first(&seen, c, 300),
        block0_wallets: b0.map(|x| x.0),
        block0_supply_pct: b0.map(|x| (x.1 * 10.0).round() / 10.0),
        smart_wallets: None,
    }
}

/// Scripted markets (real curve math) shared by the backtest tests and the live watcher tests.
#[cfg(test)]
pub mod testmarkets {
    use crate::replay::Sim;

    /// 30 different wallets push the real SOL reserve to about 48 SOL (56% of graduation) by 95 s.
    pub fn climb_to_55(s: &mut Sim) {
        for i in 0..30 {
            s.trade(5.0 + i as f64 * 3.0, &format!("g{i:02}"), true, 1.6);
        }
    }

    /// 25 different wallets trade in the first 5 minutes, 1 SOL each, about every 11 seconds.
    pub fn crowd_5min(s: &mut Sim) {
        for i in 0..25 {
            s.trade(8.0 + i as f64 * 11.5, &format!("c{i:02}"), true, 1.0);
        }
    }

    /// Ran to about 4x its launch price, fell back to about 1.1x (70% under the peak), and `returning` buyers come back.
    pub fn second_wave_market(s: &mut Sim, returning: usize) {
        for i in 0..10 {
            s.trade(5.0 + i as f64 * 3.0, &format!("a{i:02}"), true, 3.0);
        }
        for i in 0..10 {
            s.trade(40.0 + i as f64 * 5.0, &format!("d{i:02}"), false, 2.7);
        }
        for i in 0..returning {
            s.trade(110.0 + i as f64 * 4.0, &format!("n{i:02}"), true, 0.6);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const T0: i64 = 1_800_000_000_000;

    fn cfgs() -> (GradConfirm, EarlyCrowd, Breakout, SecondWave) {
        (GradConfirm::default(), EarlyCrowd::default(), Breakout::default(), SecondWave::default())
    }

    /// A trade at `sec` seconds after the launch with a chosen real SOL and price multiple of the launch price (launch price 3e-8).
    fn tr(user: &str, buy: bool, sec: f64, real: f64, mult: f64, sol: f64) -> Trade {
        let price = 3.0e-8 * mult;
        let v_tokens = 1.0e9;
        Trade { mint: "M".into(), user: user.into(), is_buy: buy, sol, tokens: sol / price, slot: 1000 + (sec * 2.5) as u64, signature: format!("{user}{sec}{buy}"), recv_ms: T0 + (sec * 1000.0) as i64, v_sol: price * v_tokens, v_tokens, real_sol: real, ..Default::default() }
    }

    fn info<'a>(launch: &'a [Trade]) -> CoinInfo<'a> {
        CoinInfo { t0: T0, creator: "creator", launch_price: 3.0e-8, launch_trades: launch, create_slot: Some(1000), has_telegram: false, creator_bad: None, ..Default::default() }
    }

    // ---------------------------------------------------------------- grad-confirm

    fn at(sec: f64) -> i64 {
        T0 + (sec * 1000.0) as i64
    }

    #[test]
    fn the_random_control_picks_a_fixed_small_share_of_coins_each_at_its_own_age() {
        let x = crate::config::RandomControl::default();
        let picked: Vec<(String, f64)> = (0..20_000).map(|i| format!("coin{i}")).filter_map(|m| { let (p, w) = mint_draws(&m); (p * 100.0 < x.sample_pct).then_some((m, w)) }).collect();
        assert!((300..500).contains(&picked.len()), "about 2%: {}", picked.len());
        let (mint, when) = picked[0].clone();
        let target = 60.0 + when * 540.0;
        let mut t = tr("a", true, 1.0, 5.0, 1.0, 1.0);
        t.mint = mint;
        let info = info(&[]);
        assert!(matches!(random_control(&x, std::slice::from_ref(&t), &info, at(target - 1.0)), Verdict::Wait(_)));
        assert!(random_control(&x, std::slice::from_ref(&t), &info, at(target + 1.0)).is_enter());
        let out = (0..).map(|i| format!("other{i}")).find(|m| mint_draws(m).0 * 100.0 >= x.sample_pct).unwrap();
        t.mint = out;
        assert!(matches!(random_control(&x, std::slice::from_ref(&t), &info, at(700.0)), Verdict::Reject(_)));
    }

    #[test]
    fn grad_confirm_waits_out_the_60_seconds_then_enters_and_not_a_second_before() {
        let (g, ..) = cfgs();
        // 55% of 85 SOL is 46.75 SOL: crossing at 100 s
        let t = vec![tr("a", true, 90.0, 40.0, 2.0, 1.0), tr("b", true, 100.0, 47.0, 2.1, 1.0), tr("c", true, 130.0, 48.0, 2.2, 1.0)];
        let c = info(&[]);
        assert!(matches!(grad_confirm(&g, &t, &c, at(120.0)), Verdict::Wait(w) if w.contains("holding above")));
        assert!(matches!(grad_confirm(&g, &t, &c, at(159.9)), Verdict::Wait(_)));
        let v = grad_confirm(&g, &t, &c, at(160.0));
        assert!(v.is_enter(), "{v:?}");
        // before the line is crossed nothing happens, however long it takes
        let low = vec![tr("a", true, 90.0, 40.0, 2.0, 1.0)];
        assert!(matches!(grad_confirm(&g, &low, &c, at(900.0)), Verdict::Wait(w) if w.contains("needs 55%")));
    }

    #[test]
    fn grad_confirm_a_dip_under_the_line_restarts_the_clock_and_a_deep_dip_abandons_for_good() {
        let (g, ..) = cfgs();
        let c = info(&[]);
        // crosses at 100 s, dips to 50% (42.5 SOL, above the 35% abandon level) at 130 s, re-crosses at 150 s
        let t = vec![tr("a", true, 100.0, 47.0, 2.0, 1.0), tr("b", false, 130.0, 42.5, 1.9, 1.0), tr("c", true, 150.0, 47.5, 2.0, 1.0)];
        assert!(matches!(grad_confirm(&g, &t, &c, at(165.0)), Verdict::Wait(_)), "60 s since the first crossing is not enough: the clock restarted at 150 s");
        assert!(grad_confirm(&g, &t, &c, at(210.0)).is_enter());
        // dips to 34% (28.9 SOL): below line - 20 = 35%: abandoned permanently, even after a recovery
        let mut d = t.clone();
        d.insert(2, tr("x", false, 135.0, 28.9, 1.5, 5.0));
        let v = grad_confirm(&g, &d, &c, at(400.0));
        assert!(matches!(&v, Verdict::Reject(w) if w.contains("fake breakout")), "{v:?}");
        // the 30% floor: with a 40% line, line - 20 = 20% but the floor of 30% abandons first
        let mut g2 = g.clone();
        g2.entry_pct = 40.0;
        let fl = vec![tr("a", true, 100.0, 34.5, 2.0, 1.0), tr("b", false, 120.0, 24.0, 1.5, 1.0)]; // 40.6% then 28.2%
        assert!(matches!(grad_confirm(&g2, &fl, &c, at(300.0)), Verdict::Reject(_)));
    }

    #[test]
    fn grad_confirm_is_for_coins_still_in_the_band_and_alive() {
        let (g, ..) = cfgs();
        let c = info(&[]);
        // ran straight past 75% (line + 20): not bought
        let past = vec![tr("a", true, 100.0, 47.0, 2.0, 1.0), tr("b", true, 140.0, 66.0, 3.0, 1.0)];
        assert!(matches!(grad_confirm(&g, &past, &c, at(165.0)), Verdict::Reject(w) if w.contains("above the line")));
        // creator sold
        let sold = vec![tr("a", true, 100.0, 47.0, 2.0, 1.0), tr("creator", false, 110.0, 46.9, 2.0, 0.1)];
        assert!(matches!(grad_confirm(&g, &sold, &c, at(165.0)), Verdict::Reject(w) if w.contains("creator")));
        // a completed curve
        let done = vec![tr("a", true, 100.0, 85.0, 4.0, 1.0)];
        assert!(matches!(grad_confirm(&g, &done, &c, at(165.0)), Verdict::Reject(w) if w.contains("complete")));
    }

    // ---------------------------------------------------------------- early-crowd

    /// `n` different wallets trading inside the first 5 minutes, price steady.
    fn crowd(n: usize) -> Vec<Trade> {
        (0..n).map(|i| tr(&format!("w{i:02}"), true, 10.0 + i as f64 * 10.0, 8.0 + i as f64 * 0.3, 1.2, 0.5)).collect()
    }

    #[test]
    fn early_crowd_needs_21_traders_in_5_minutes_and_decides_only_at_5_minutes() {
        let (_, x, ..) = cfgs();
        let c = info(&[]);
        assert!(matches!(early_crowd(&x, &crowd(25), &c, at(200.0)), Verdict::Wait(_)));
        assert!(early_crowd(&x, &crowd(21), &c, at(300.0)).is_enter(), "exactly 21 traders is enough");
        let v = early_crowd(&x, &crowd(20), &c, at(300.0));
        assert!(matches!(&v, Verdict::Reject(w) if w.contains("20 traders") && w.contains("needs 21")), "{v:?}");
        // the creator does not count as a trader
        let mut with_creator = crowd(20);
        with_creator.push(tr("creator", true, 5.0, 1.0, 1.0, 0.5));
        assert!(matches!(early_crowd(&x, &with_creator, &c, at(300.0)), Verdict::Reject(_)));
        // trades after the 5 minutes do not count
        let mut late = crowd(20);
        late.push(tr("late", true, 299.0, 9.0, 1.2, 0.5));
        assert!(early_crowd(&x, &late, &c, at(300.0)).is_enter(), "299 s is inside");
        let mut too_late = crowd(20);
        too_late.push(tr("late", true, 310.0, 9.0, 1.2, 0.5));
        assert!(matches!(early_crowd(&x, &too_late, &c, at(315.0)), Verdict::Reject(_)));
        // the decision moment passes
        assert!(matches!(early_crowd(&x, &crowd(25), &c, at(340.0)), Verdict::Reject(w) if w.contains("passed")));
    }

    #[test]
    fn early_crowd_telegram_is_a_bonus_not_a_requirement() {
        let (_, x, ..) = cfgs();
        let mut c = info(&[]);
        assert!(matches!(early_crowd(&x, &crowd(18), &c, at(300.0)), Verdict::Reject(_)), "no Telegram: 18 is not enough");
        c.has_telegram = true;
        let v = early_crowd(&x, &crowd(18), &c, at(300.0));
        assert!(v.is_enter(), "a Telegram link counts as 3 traders: {v:?}");
        assert!(matches!(early_crowd(&x, &crowd(17), &c, at(300.0)), Verdict::Reject(_)), "the bonus is only 3");
        c.has_telegram = false;
        assert!(early_crowd(&x, &crowd(21), &c, at(300.0)).is_enter(), "no Telegram link and 21 traders still enters");
    }

    fn launch_buys(n: usize, tokens_each: f64) -> Vec<Trade> {
        (0..n).map(|i| Trade { mint: "M".into(), user: format!("snipe{i}"), is_buy: true, sol: 0.5, tokens: tokens_each, slot: 1000, signature: format!("l{i}"), recv_ms: T0, v_sol: 30.0, v_tokens: 1.0e9, real_sol: 0.0, ..Default::default() }).collect()
    }

    #[test]
    fn early_crowd_creation_block_limits_are_under_20_wallets_and_under_50_percent_of_supply() {
        let (_, x, ..) = cfgs();
        let t = crowd(25);
        let l19 = launch_buys(19, 1.0e6);
        assert!(early_crowd(&x, &t, &info(&l19), at(300.0)).is_enter(), "19 other wallets is fine");
        let l20 = launch_buys(20, 1.0e6);
        assert!(matches!(early_crowd(&x, &t, &info(&l20), at(300.0)), Verdict::Reject(w) if w.contains("creation block")), "20 or more is skipped");
        // 4 wallets that together bought 50% of the supply
        let half = launch_buys(4, 125_000_000.0);
        assert!(matches!(early_crowd(&x, &t, &info(&half), at(300.0)), Verdict::Reject(w) if w.contains("50%")));
        let under = launch_buys(4, 124_000_000.0);
        assert!(early_crowd(&x, &t, &info(&under), at(300.0)).is_enter(), "49.6% of the supply is under the limit");
        // the creator's own creation-slot buys are not "other wallets"
        let mut own = launch_buys(19, 1.0e6);
        own.push(Trade { user: "creator".into(), signature: "own".into(), ..own[0].clone() });
        assert!(early_crowd(&x, &t, &info(&own), at(300.0)).is_enter());
        // unknown creation slot: not measured, not entered
        let mut c = info(&[]);
        c.create_slot = None;
        assert!(matches!(early_crowd(&x, &t, &c, at(300.0)), Verdict::Reject(w) if w.contains("not measured")));
    }

    #[test]
    fn early_crowd_creator_reputation_and_a_collapsed_price_stop_it() {
        let (_, x, ..) = cfgs();
        let mut c = info(&[]);
        c.creator_bad = Some("on the blacklist");
        assert!(matches!(early_crowd(&x, &crowd(25), &c, at(300.0)), Verdict::Reject(w) if w.contains("reputation")));
        let c = info(&[]);
        let mut t = crowd(25);
        t.push(tr("dump", false, 290.0, 5.0, 0.6, 2.0)); // price 0.6x against a peak of 1.2x: 50% under
        assert!(matches!(early_crowd(&x, &t, &c, at(300.0)), Verdict::Reject(w) if w.contains("below its peak")));
        t.retain(|x| x.user != "dump");
        t.push(tr("creator", false, 100.0, 8.0, 1.1, 0.1));
        assert!(matches!(early_crowd(&x, &t, &c, at(300.0)), Verdict::Reject(w) if w.contains("creator has sold")));
    }

    // ---------------------------------------------------------------- breakout

    /// Slow drift around 1.0x for 30 s, 25 SOL in the curve.
    fn calm(real: f64) -> Vec<Trade> {
        (0..12).map(|i| tr(&format!("c{i}"), i % 3 != 0, 40.0 + i as f64 * 3.0, real, 1.0 + (i % 2) as f64 * 0.01, 0.4)).collect()
    }

    #[test]
    fn breakout_needs_20_sol_and_a_buy_two_percent_above_the_60_slot_high() {
        let (.., b, _) = cfgs();
        let c = info(&[]);
        let mut t = calm(25.0);
        // 60 slots is 24 s: the window high is 1.01x. A buy at 1.05x is 3.96% above it
        t.push(tr("up", true, 78.0, 25.5, 1.05, 1.0));
        let v = breakout(&b, &t, &c, at(78.0));
        assert!(v.is_enter(), "{v:?}");
        // the same price move with only 19.9 SOL in the curve
        let mut poor = calm(19.5);
        poor.push(tr("up", true, 78.0, 19.9, 1.05, 1.0));
        assert!(matches!(breakout(&b, &poor, &c, at(78.0)), Verdict::Wait(w) if w.contains("needs 20")));
        // only 1.5% above the high: not enough
        let mut weak = calm(25.0);
        weak.push(tr("up", true, 78.0, 25.2, 1.0251, 1.0));
        assert!(matches!(breakout(&b, &weak, &c, at(78.0)), Verdict::Wait(w) if w.contains("needs +2%")));
        // a sell at the high does not count: it needs fresh buying
        let mut sell = calm(25.0);
        sell.push(tr("up", false, 78.0, 25.5, 1.05, 1.0));
        assert!(matches!(breakout(&b, &sell, &c, at(78.0)), Verdict::Wait(w) if w.contains("not a buy")));
    }

    #[test]
    fn breakout_window_is_60_slots_and_old_highs_do_not_count() {
        let (.., b, _) = cfgs();
        let c = info(&[]);
        // a spike to 1.5x at 50 s, then a calm 1.0x; at 120 s the spike is more than 60 slots (24 s) old
        let mut t = vec![tr("s", true, 50.0, 24.0, 1.5, 1.0)];
        t.extend((0..8).map(|i| tr(&format!("c{i}"), true, 80.0 + i as f64 * 4.0, 25.0, 1.0, 0.4)));
        t.push(tr("up", true, 118.0, 25.5, 1.05, 1.0));
        assert!(breakout(&b, &t, &c, at(118.0)).is_enter(), "the old 1.5x spike is outside the 60 slot window");
        // inside the window the same spike blocks it
        let mut u = vec![tr("s", true, 100.0, 24.0, 1.5, 1.0)];
        u.extend((0..8).map(|i| tr(&format!("c{i}"), true, 101.0 + i as f64 * 2.0, 25.0, 1.0, 0.4)));
        u.push(tr("up", true, 118.0, 25.5, 1.05, 1.0));
        assert!(!breakout(&b, &u, &c, at(118.0)).is_enter());
        // without slots (older recordings) the fallback is the last 24 s
        let strip = |v: &mut Vec<Trade>| v.iter_mut().for_each(|x| x.slot = 0);
        strip(&mut t);
        assert!(breakout(&b, &t, &c, at(118.0)).is_enter());
        strip(&mut u);
        assert!(!breakout(&b, &u, &c, at(118.0)).is_enter());
    }

    // ---------------------------------------------------------------- second-wave

    /// Ran to 2.4x, fell to 1.0x (58% under the peak), and now buyers are back.
    fn wave(buyers: usize, each_sol: f64) -> Vec<Trade> {
        let mut v = vec![tr("a", true, 20.0, 10.0, 1.5, 1.0), tr("b", true, 40.0, 14.0, 2.4, 1.0), tr("c", false, 70.0, 12.0, 1.2, 2.0), tr("d", false, 120.0, 11.0, 1.0, 1.0)];
        for i in 0..buyers {
            v.push(tr(&format!("n{i}"), true, 150.0 + i as f64 * 2.0, 12.0 + i as f64 * 0.2, 1.0 + i as f64 * 0.01, each_sol));
        }
        v
    }

    #[test]
    fn second_wave_needs_a_2x_run_a_50_percent_giveback_and_returning_flow() {
        let (.., w) = cfgs();
        let c = info(&[]);
        let v = second_wave(&w, &wave(5, 0.5), &c, at(165.0));
        assert!(v.is_enter(), "5 buyers, 2.5 SOL net flow: {v:?}");
        // only 4 distinct buyers
        assert!(matches!(second_wave(&w, &wave(4, 0.5), &c, at(165.0)), Verdict::Wait(m) if m.contains("4 buyers")));
        // 5 buyers but net flow exactly 1 SOL is not above 1 SOL
        assert!(matches!(second_wave(&w, &wave(5, 0.2), &c, at(165.0)), Verdict::Wait(_)));
        // never doubled: no second wave
        let mut flat = wave(5, 0.5);
        flat.retain(|t| t.user != "b");
        assert!(matches!(second_wave(&w, &flat, &c, at(165.0)), Verdict::Wait(m) if m.contains("needs 2x")));
        // gave back less than half of the peak (peak 2.4x, now 1.4x = 42% under)
        let mut small = wave(5, 0.5);
        for t in small.iter_mut().filter(|t| t.user.starts_with('n') || t.user == "c" || t.user == "d") {
            t.v_sol = t.v_sol * 1.4;
        }
        assert!(matches!(second_wave(&w, &small, &c, at(165.0)), Verdict::Wait(m) if m.contains("gave back")));
        // a sell-off in the window cancels the flow
        let mut sells = wave(5, 0.5);
        sells.push(tr("big", false, 160.0, 12.0, 1.0, 3.0));
        assert!(matches!(second_wave(&w, &sells, &c, at(165.0)), Verdict::Wait(_)));
        // flows older than 30 s are not counted
        assert!(matches!(second_wave(&w, &wave(5, 0.5), &c, at(300.0)), Verdict::Wait(_)));
    }

    // ---------------------------------------------------------------- fill drift

    #[test]
    fn fill_prices_read_the_curve_at_0_1_and_2_5_seconds_and_drift_is_the_move_against_the_buyer() {
        let at_ms = |ms: i64| -> Option<Curve> {
            let v_sol = 40.0 + (ms - 10_000) as f64 / 1000.0 * 2.0; // buying pushes the curve up 2 SOL a second
            Some(Curve { v_sol, v_tokens: 1.073e9 * 30.0 / v_sol, real_sol: v_sol - 30.0 })
        };
        let p = fill_prices(&at_ms, 10_000, 0.1).unwrap();
        assert!(p.p0 < p.p1 && p.p1 < p.p25);
        assert!((drift_pct(p.p0, p.p1) - ((p.p1 / p.p0 - 1.0) * 100.0)).abs() < 1e-12);
        assert!(drift_pct(p.p0, p.p25) > drift_pct(p.p0, p.p1));
        assert_eq!(drift_pct(0.0, 1.0), 0.0);
        // no data at one of the moments: nothing is logged
        let gap = |ms: i64| if ms > 11_000 { None } else { at_ms(ms) };
        assert!(fill_prices(&gap, 10_000, 0.1).is_none());
    }

    #[test]
    fn features_are_logged_for_every_lane_and_smart_wallets_are_honestly_unavailable() {
        let (.., b, _) = cfgs();
        let launch = launch_buys(3, 1.0e6);
        let c = info(&launch);
        let mut t = wave(5, 0.5);
        t.extend(crowd(6));
        let f = features(&t, &c, at(165.0), &b);
        assert!(f.peak_multiple >= 2.0 && f.giveback_pct > 50.0 && f.net_flow_30s_sol > 0.0);
        assert_eq!(f.block0_wallets, Some(3));
        assert_eq!(f.smart_wallets, None);
        let json = serde_json::to_string(&f).unwrap();
        for k in ["peakMultiple", "givebackPct", "netFlow30sSol", "priceVsHighPct", "block0Wallets", "smartWallets"] {
            assert!(json.contains(k), "{k} in {json}");
        }
    }

    #[test]
    fn launch_boost_points_lower_the_trader_bar_by_that_many_percent_and_zero_changes_nothing() {
        let (_, x, ..) = cfgs();
        let mut c = info(&[]);
        assert!(matches!(early_crowd(&x, &crowd(20), &c, at(300.0)), Verdict::Reject(_)));
        c.boost_pts = 8.0;
        assert!(early_crowd(&x, &crowd(20), &c, at(300.0)).is_enter(), "21 traders lowered by 8% needs 20");
        assert!(matches!(early_crowd(&x, &crowd(19), &c, at(300.0)), Verdict::Reject(_)), "a boost is small: 19 is still not enough");
        c.boost_pts = 0.0;
        assert!(early_crowd(&x, &crowd(21), &c, at(300.0)).is_enter());
    }

    /// SPEC 6g (arXiv 2610.39458: following early-buyer groups lost money out of sample in 32 of 32 configurations): no lane may enter
    /// because early buyers are "smart". The wallet feature stays unmeasured and no lane rule reads it.
    #[test]
    fn no_lane_enters_because_early_buyers_are_smart() {
        let f = features(&crowd(25), &info(&[]), at(300.0), &crate::config::Breakout::default());
        assert_eq!(f.smart_wallets, None);
        for (name, src) in [("setups.rs", include_str!("setups.rs")), ("presets.rs", include_str!("presets.rs")), ("meta.rs", include_str!("meta.rs")), ("recheck.rs", include_str!("recheck.rs")), ("structure.rs", include_str!("structure.rs")), ("signals.rs", include_str!("signals.rs")), ("allocator.rs", include_str!("allocator.rs")), ("deployers.rs", include_str!("deployers.rs"))] {
            let code = src.split("#[cfg(test)]").next().unwrap();
            for word in ["smart_wallet", "smart_buyer", "early_buyer", "smart_money", "top_early"] {
                assert!(!code.contains(word), "{name} reads {word}");
            }
        }
        // in strategies.rs the wallet feature only appears as the logged, always-None field
        let code = include_str!("strategies.rs").split("#[cfg(test)]").next().unwrap();
        let uses: Vec<&str> = code.lines().filter(|l| l.contains("smart_wallets") && !l.trim_start().starts_with("///")).collect();
        assert!(uses.iter().all(|l| l.contains("pub smart_wallets") || l.trim() == "smart_wallets: None,"), "{uses:?}");
    }
}
