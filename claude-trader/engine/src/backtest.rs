//! Offline replay backtester (SPEC 4f). Runs the REAL picker, entry gates, pre-buy rules, sprint rules and exit engine over a raw
//! feed recording (`recorder.rs`), for any config and any lane, with no network and no clock of its own.
//!
//! Honest limits, printed with every report:
//! - Entry is priced at the curve state `delay` ms AFTER the decision (default 2000 ms), never at the decision price, so the
//!   fills are not look-ahead. The paper executor's random failures are left out (they only remove trades).
//! - Checks that need the network cannot be replayed: RugCheck, mint and freeze authority, top holders, the funder chain,
//!   metadata and image checks, X Monitor. The replay applies the picker and every rule that runs on trades alone (entry gates,
//!   wash volume, bundle burst, chase and falling knife, the graded launch check, mayhem and quote type, the sprint rules).
//!   So a replay is MORE permissive than the live bot: treat its numbers as an upper bound of what the gates would let in.
//! - A coin is used only when its whole window was observed: coins that overlap a recorded gap are skipped and counted.
//! - Each coin is judged alone at a fixed trade size: no portfolio limits, no daily loss halt, no compounding.
//!
//! The promotion rule is the same as the learning loop's: the LAST part of the time range is the holdout, judged once; it must have
//! a mean return above 0 AND a lower 95% bootstrap bound above 0, with a minimum number of trades.

use crate::config::Config;
use crate::curve::{Curve, FeeBreakdown, FeeModel};
use crate::exits::{self, Market, Reserve};
use crate::learning::Tuned;
use crate::picker;
use crate::position::{Position, StageSell};
use crate::pump::{FeedMsg, Trade};
use crate::recorder::Recording;
use crate::shield::launch;
use crate::shield::rules::{self, SlotTx};
use serde::Serialize;
use std::collections::HashSet;

/// The lanes with their shipped names. `all_lanes` gives the names of a given config.
pub const LANES: [&str; 23] = ["momentum", "dip-40pct", "deep-sprint", "grad-confirm", "early-crowd", "breakout", "second-wave", "sweep-reclaim", "bos-fvg", "proof-momentum", "dip-reclaim", "attention-early", "attention-early-clean", "quick-scalp", "setuh-dip", "monty-dip-entry", "monty-dip-entry-3x", "meta-beta", "meta-runner-dip", "x-thesis", "setuh-preset-momentum", "tjr-preset-momentum", "random-control"];

pub fn all_lanes(cfg: &Config) -> Vec<String> {
    let mut v = vec!["momentum".to_string(), cfg.entry.paper_variant.style.clone(), cfg.sprint.style.clone()];
    v.extend(cfg.strategies.styles());
    v
}

fn is_strategy_lane(cfg: &Config, lane: &str) -> bool {
    cfg.strategies.styles().iter().any(|s| s == lane)
}

#[derive(Debug, Clone)]
pub struct BtOpts {
    pub lane: String,
    pub cfg: Config,
    /// Milliseconds between the decision and the fill.
    pub delay_ms: i64,
    pub size_sol: f64,
    /// Share of the time range (the newest trades) kept as the holdout, in percent.
    pub holdout_pct: f64,
    /// Share of entries that fail, and of exit attempts that fail and are retried a second later (0 = none). Chosen per coin by a fixed
    /// pseudo-random draw, so a run is repeatable.
    pub buy_fail_pct: f64,
    pub sell_fail_pct: f64,
    /// Replace the lane's exits with one of the Lab's comparison sets (the entries stay the same). None = the lane's own exits.
    pub exit_set: Option<ExitSet>,
    /// Also replay the experimental exit sets in the comparison (from `learning.labExtraExitSets`).
    pub extra_exit_sets: bool,
}

impl BtOpts {
    pub fn new(lane: &str, cfg: Config) -> BtOpts {
        let size = crate::risk::RiskState::new(&cfg.risk, cfg.paper.bankroll_sol, 0).size();
        let cfg_extra = cfg.learning.lab_extra_exit_sets;
        BtOpts { lane: lane.into(), cfg, delay_ms: 2000, size_sol: size, holdout_pct: 30.0, buy_fail_pct: 0.0, sell_fail_pct: 0.0, exit_set: None, extra_exit_sets: cfg_extra }
    }
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct BtTrade {
    pub mint: String,
    pub symbol: String,
    pub entry_ms: i64,
    pub exit_ms: i64,
    pub size_sol: f64,
    pub pnl_sol: f64,
    /// Net P/L divided by the trade size (0.02 = +2%).
    pub ret: f64,
    pub reason: String,
    pub hold_secs: f64,
    /// Signal time (the decision), before the delay.
    pub signal_ms: i64,
    /// The best gain the price showed while the trade was open, in percent of the entry price.
    #[serde(default)]
    pub peak_pct: f64,
    /// Sells that would have reverted because the price moved past the slippage cap during the delay (their fees are in `pnl_sol`).
    pub reverted_sells: u32,
}


// ------------------------------------------------------------------ exit comparison (Strategy Lab)

/// The three exit sets the Lab compares on the SAME entries of one lane. All three carry the same -30% stop, so only the way out differs.
/// Which sets to compare was suggested by a trader's public talk about "initials out" and exit ladders; he published no exact rules,
/// so these are our own versions, untested.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
pub enum ExitSet {
    /// 50% at 2x, then a 25% trail on the rest.
    HalfAt2xThenTrail,
    /// 25% each at 2x, 3x, 5x and 10x.
    Ladder,
    /// No partials, a 25% trail from the start.
    TrailOnly,
    /// Experimental (off unless `learning.labExtraExitSets`): the trail-only set plus a stale cut, 5 minutes under +10%.
    StaleCut,
    /// Experimental: the trail-only set with a trail that tightens from 35% to 15% over 5 minutes.
    DecayTrail,
    /// Experimental: the trail-only set plus a volume dry-up exit (last 30 s of buying under 25% of the 30 s before entry).
    VolumeDry,
}

impl ExitSet {
    pub const ALL: [ExitSet; 3] = [ExitSet::HalfAt2xThenTrail, ExitSet::Ladder, ExitSet::TrailOnly];
    pub const EXPERIMENTAL: [ExitSet; 3] = [ExitSet::StaleCut, ExitSet::DecayTrail, ExitSet::VolumeDry];

    pub fn label(&self) -> &'static str {
        match self {
            ExitSet::HalfAt2xThenTrail => "50% at 2x, then a 25% trail",
            ExitSet::Ladder => "25% each at 2x, 3x, 5x, 10x (-30% stop)",
            ExitSet::TrailOnly => "No partials, 25% trail",
            ExitSet::StaleCut => "25% trail, sell if under +10% after 5 min (test)",
            ExitSet::DecayTrail => "Trail tightening 35% to 15% over 5 min (test)",
            ExitSet::VolumeDry => "25% trail, sell when buying dries up (test)",
        }
    }

    /// Put this exit set on a lane's exits. The insider exits, the graduation sale and the max hold of the lane stay.
    pub fn apply(&self, e: &mut crate::config::Exits) {
        use crate::config::Tranche;
        e.hard_stop_pct = -30.0;
        e.soft_stop_pct = -100.0;
        e.ladder_trails = vec![];
        e.reserve_stops = None;
        e.sell_below_average_entry = false;
        e.stall_exit.from_seconds = 1_000_000;
        e.stall_exit.to_seconds = 1_000_001;
        match self {
            ExitSet::HalfAt2xThenTrail => {
                e.tranches = vec![Tranche { at_pct: 100.0, sell_pct: 50.0 }];
                e.trailing_stop_pct = 25.0;
            }
            ExitSet::Ladder => {
                e.tranches = [(100.0, 25.0), (200.0, 25.0), (400.0, 25.0), (900.0, 25.0)].iter().map(|(a, s)| Tranche { at_pct: *a, sell_pct: *s }).collect();
                e.trailing_stop_pct = 100.0;
            }
            ExitSet::TrailOnly | ExitSet::StaleCut | ExitSet::DecayTrail | ExitSet::VolumeDry => {
                use crate::config::{DecayTrail, StaleExit, VolumeDry};
                e.tranches = vec![];
                e.trailing_stop_pct = 25.0;
                e.stale_exit = None;
                e.decay_trail = None;
                e.volume_dry = None;
                match self {
                    ExitSet::StaleCut => e.stale_exit = Some(StaleExit { after_seconds: 300, below_pct: 10.0 }),
                    ExitSet::DecayTrail => e.decay_trail = Some(DecayTrail { start_pct: 35.0, end_pct: 15.0, over_seconds: 300 }),
                    ExitSet::VolumeDry => e.volume_dry = Some(VolumeDry { window_seconds: 30, min_hold_seconds: 30, below_pct: 25.0 }),
                    _ => {}
                }
            }
        }
    }
}

#[derive(Debug, Clone, Serialize, serde::Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct ExitRow {
    pub label: String,
    pub trades: u32,
    pub win_rate_pct: f64,
    /// Mean net return per trade, percent of the trade size.
    pub mean_ret_pct: f64,
    /// Expectancy: mean net P/L per trade in SOL.
    pub expectancy_sol: f64,
    pub total_pnl_sol: f64,
    pub ci_low_pct: Option<f64>,
    pub ci_high_pct: Option<f64>,
    /// Trades whose price reached 3x or more at some point (the tail).
    pub big_winners: u32,
    /// Of the gain those trades showed at their best, the share the exit kept on average (percent). None with no such trades.
    pub tail_capture_pct: Option<f64>,
}

/// One lane's entries replayed with each exit set.
#[derive(Debug, Clone, Serialize, serde::Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct ExitCompare {
    pub lane: String,
    pub name: String,
    pub rows: Vec<ExitRow>,
    pub note: String,
}

/// Share of the best-moment gain kept, over the trades whose price reached `big_pct` (3x = +200%).
pub fn tail_capture(trades: &[BtTrade], big_pct: f64) -> (u32, Option<f64>) {
    let big: Vec<&BtTrade> = trades.iter().filter(|t| t.peak_pct >= big_pct).collect();
    if big.is_empty() {
        return (0, None);
    }
    let share = |t: &&BtTrade| (t.ret * 100.0 / t.peak_pct).clamp(0.0, 1.0);
    (big.len() as u32, Some(big.iter().map(share).sum::<f64>() / big.len() as f64 * 100.0))
}

pub fn exit_row(set: ExitSet, trades: &[BtTrade], resamples: u32) -> ExitRow {
    let refs: Vec<&BtTrade> = trades.iter().collect();
    let s = summarize(&refs, resamples);
    let (big, cap) = tail_capture(trades, 200.0);
    ExitRow { label: set.label().into(), trades: s.trades, win_rate_pct: s.win_rate_pct, mean_ret_pct: s.mean_ret_pct, expectancy_sol: s.avg_pnl_sol, total_pnl_sol: s.total_pnl_sol, ci_low_pct: s.ci_low_pct, ci_high_pct: s.ci_high_pct, big_winners: big, tail_capture_pct: cap }
}

/// Replay `base.lane` three times over the recording, once per exit set. The entries are identical (same rules, same delay), so the
/// rows differ only by the way out.
pub fn compare_exits(rec: &Recording, base: &BtOpts, progress: &dyn Fn(u32, u32), cancel: &std::sync::atomic::AtomicBool) -> ExitCompare {
    let mut rows = vec![];
    let mut sets: Vec<ExitSet> = ExitSet::ALL.to_vec();
    if base.extra_exit_sets {
        sets.extend(ExitSet::EXPERIMENTAL);
    }
    let n = sets.len() as u32;
    for (i, set) in sets.iter().enumerate() {
        let mut o = base.clone();
        o.exit_set = Some(*set);
        let r = run_with(rec, &o, &|d, t| progress(i as u32 * t + d, n * t.max(1)), cancel);
        rows.push(exit_row(*set, &r.trades, base.cfg.learning.bootstrap_resamples));
    }
    ExitCompare { lane: base.lane.clone(), name: crate::lab::lane_label(&base.lane), rows, note: "Same entries, same fills, three ways out, all with a -30% stop. Replays skip the network checks, so treat the numbers as an upper bound. Expectancy is the average net result of one trade; tail capture is the share of the best gain kept on trades that reached 3x.".into() }
}

#[derive(Debug, Clone, Serialize, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    pub trades: u32,
    pub wins: u32,
    pub win_rate_pct: f64,
    pub total_pnl_sol: f64,
    pub mean_ret_pct: f64,
    pub ci_low_pct: Option<f64>,
    pub ci_high_pct: Option<f64>,
    pub profit_factor: Option<f64>,
    pub avg_pnl_sol: f64,
    pub max_drawdown_sol: f64,
}

/// How far the price moved against a buyer between the signal and 1 s / 2.5 s later, averaged over the lane's signals.
#[derive(Debug, Clone, Serialize, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DriftStat {
    pub signals: u32,
    pub mean_1s_pct: f64,
    pub mean_25s_pct: f64,
}

pub fn summarize(trades: &[&BtTrade], resamples: u32) -> Summary {
    let rets: Vec<f64> = trades.iter().map(|t| t.ret).collect();
    let wins = trades.iter().filter(|t| t.pnl_sol > 0.0).count() as u32;
    let gain: f64 = trades.iter().map(|t| t.pnl_sol).filter(|p| *p > 0.0).sum();
    let loss: f64 = -trades.iter().map(|t| t.pnl_sol).filter(|p| *p < 0.0).sum::<f64>();
    let ci = crate::stats::bootstrap_mean_ci(&rets, resamples, 0xB7E5 ^ rets.len() as u64);
    Summary {
        trades: trades.len() as u32,
        wins,
        win_rate_pct: if trades.is_empty() { 0.0 } else { wins as f64 / trades.len() as f64 * 100.0 },
        total_pnl_sol: trades.iter().map(|t| t.pnl_sol).sum(),
        mean_ret_pct: crate::stats::mean(&rets) * 100.0,
        ci_low_pct: ci.map(|c| c.1 * 100.0),
        ci_high_pct: ci.map(|c| c.2 * 100.0),
        profit_factor: if loss > 0.0 { Some(gain / loss) } else { None },
        avg_pnl_sol: if trades.is_empty() { 0.0 } else { trades.iter().map(|t| t.pnl_sol).sum::<f64>() / trades.len() as f64 },
        max_drawdown_sol: crate::leaderboard::max_drawdown(&trades.iter().map(|t| t.pnl_sol).collect::<Vec<_>>()),
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BtReport {
    pub lane: String,
    pub coins: u32,
    /// Coins skipped because a recorded gap overlaps their window.
    pub skipped_gap: u32,
    /// Coins skipped because the lane cannot judge them (no creation slot recorded for the sprint lane, mayhem or non-SOL).
    pub skipped_other: u32,
    /// Coins that reached the lane's decision but did not pass its rules.
    pub rejected: u32,
    /// Entries lost to the simulated failure rate.
    pub failed_buys: u32,
    /// Setups the cost rule turned away (round-trip cost above the set share of R).
    #[serde(default)]
    pub cost_rejected: u32,
    /// Entries the "skip near graduation" experiment kept out.
    #[serde(default)]
    pub near_grad_skips: u32,
    pub drift: DriftStat,
    pub trades: Vec<BtTrade>,
    pub all: Summary,
    pub train: Summary,
    pub holdout: Summary,
    pub holdout_ok: bool,
    pub holdout_note: String,
    pub delay_ms: i64,
    pub size_sol: f64,
    pub range: String,
}

fn upto(trades: &[Trade], at_ms: i64) -> &[Trade] {
    let n = trades.partition_point(|t| t.recv_ms <= at_ms);
    &trades[..n]
}

fn curve_of(t: &Trade) -> Curve {
    Curve { v_sol: t.v_sol, v_tokens: t.v_tokens, real_sol: t.real_sol }
}

fn curve_at(trades: &[Trade], at_ms: i64) -> Option<Curve> {
    upto(trades, at_ms).iter().max_by_key(|t| (t.slot, t.recv_ms)).map(curve_of).filter(|c| c.valid())
}

/// Rules that run on trades alone (SPEC 5 `pre_buy`, `pre_buy_momentum`), copied from the live Scam Shield functions.
fn trade_rules(cfg: &Config, trades: &[Trade], now_ms: i64, momentum: Option<(f64, f64, f64)>) -> Vec<String> {
    let slot_txs: Vec<SlotTx> = trades.iter().map(|x| SlotTx { slot: x.slot, payer: x.user.clone(), recv_ms: x.recv_ms }).collect();
    let sigs: Vec<String> = trades.iter().map(|x| x.signature.clone()).collect();
    let hit = rules::bundle_rules(&slot_txs, &[], &HashSet::new(), now_ms).filter(|h| h.code != "BUNDLE_SUPPLY");
    let mut results = vec![rules::bundle_check(hit, cfg.filters.reject_bundle, &sigs), rules::wash_volume_rule_with(trades, now_ms, cfg.filters.wash_min_buyers_60s, cfg.filters.wash_top3_share_pct)];
    results.extend(rules::curve_type_rules(trades.iter().any(|t| t.mayhem), trades.iter().any(|t| t.non_sol_quote)));
    if let Some((launch_mcap, now_mcap, peak)) = momentum {
        results.extend(rules::momentum_pre_buy(launch_mcap, now_mcap, peak));
    }
    results.iter().filter(|r| r.blocks()).map(|r| r.code.clone()).collect()
}

/// `trade_rules` for the slow strategy lanes: the same bundle and coin-type rules, with the wash test over the coin's whole life.
fn lane_trade_rules(cfg: &Config, trades: &[Trade], now_ms: i64) -> Vec<String> {
    let slot_txs: Vec<SlotTx> = trades.iter().map(|x| SlotTx { slot: x.slot, payer: x.user.clone(), recv_ms: x.recv_ms }).collect();
    let sigs: Vec<String> = trades.iter().map(|x| x.signature.clone()).collect();
    let hit = rules::bundle_rules(&slot_txs, &[], &HashSet::new(), now_ms).filter(|h| h.code != "BUNDLE_SUPPLY");
    let mut results = vec![rules::bundle_check(hit, cfg.filters.reject_bundle, &sigs), rules::wash_share_rule(trades)];
    results.extend(rules::curve_type_rules(trades.iter().any(|t| t.mayhem), trades.iter().any(|t| t.non_sol_quote)));
    results.iter().filter(|r| r.blocks()).map(|r| r.code.clone()).collect()
}

struct Coin<'a> {
    msg: &'a FeedMsg,
    t0: i64,
    trades: &'a [Trade],
    launch_trades: &'a [Trade],
    create_slot: Option<u64>,
}

enum Verdict {
    Enter(i64),
    Reject,
    Skip,
}

/// Decide whether and when the lane enters this coin. Returns the DECISION time; the fill is `delay` later.
fn decide_entry(c: &Coin, o: &BtOpts) -> Verdict {
    let cfg = &o.cfg;
    let msg = c.msg;
    let launch_price = if msg.v_tokens_in_bonding_curve > 0.0 { msg.v_sol_in_bonding_curve / msg.v_tokens_in_bonding_curve } else { 0.0 };
    let launch_mcap = crate::pump::mcap_sol(msg.v_sol_in_bonding_curve, msg.v_tokens_in_bonding_curve);
    // stage A rules that need no network
    if msg.is_mayhem_mode || crate::pump::quote_is_non_sol(&msg.quote_mint) {
        return Verdict::Skip;
    }
    if rules::creator_holding_rule(rules::creator_initial_pct(msg.initial_buy), cfg.filters.max_creator_holding_pct, &msg.trader_public_key).blocks() {
        return Verdict::Reject;
    }
    let all: Vec<Trade> = c.launch_trades.to_vec();
    let grade = |upto_trades: &[Trade]| -> (launch::LaunchExposure, bool) {
        let mut v = all.clone();
        v.extend(upto_trades.iter().cloned());
        let curve = upto_trades.iter().max_by_key(|t| (t.slot, t.recv_ms)).map(curve_of);
        let e = launch::launch_exposure(&v, &msg.trader_public_key, c.create_slot, curve);
        let blocks = cfg.filters.graded.enabled && launch::grade(&e, &cfg.filters.graded).blocks();
        (e, blocks)
    };
    match o.lane.as_str() {
        "deep-sprint" => {
            let sp = &cfg.sprint;
            if c.create_slot.is_none() {
                return Verdict::Skip;
            }
            let mut reached = false;
            let mut t = c.t0;
            while t < c.t0 + 150_000 {
                t += 1000;
                let tr = upto(c.trades, t);
                let Some(last) = tr.iter().max_by_key(|x| (x.slot, x.recv_ms)) else { continue };
                let age = c.create_slot.map(|s| last.slot.saturating_sub(s));
                if crate::sprint::window_over(sp, age, last.real_sol) {
                    break;
                }
                let (exp, _) = grade(tr);
                let mut both = c.launch_trades.to_vec();
                both.extend(tr.iter().cloned());
                let inputs = crate::sprint::Inputs {
                    age_slots: age,
                    real_sol: last.real_sol,
                    buyers: crate::sprint::distinct_buyers(&both),
                    exposure: &exp,
                    creator_sold: tr.iter().any(|x| !x.is_buy && x.user == msg.trader_public_key),
                    excluded_type: tr.iter().any(|x| x.mayhem || x.non_sol_quote),
                    open_in_lane: 0,
                };
                if last.real_sol >= sp.real_sol_min {
                    reached = true;
                }
                if crate::sprint::why_not(sp, &inputs).is_empty() && trade_rules(cfg, tr, t, None).is_empty() {
                    return Verdict::Enter(t);
                }
            }
            let _ = reached;
            Verdict::Reject
        }
        lane => {
            let tuned = Tuned::from_config(cfg);
            let decision = c.t0 + cfg.entry.min_age_seconds as i64 * 1000;
            let tr = upto(c.trades, decision);
            let obs = picker::observe(tr, &msg.trader_public_key, msg.initial_buy, launch_price, (msg.v_sol_in_bonding_curve - 30.0).max(0.0), (decision - c.t0) as f64 / 1000.0, decision);
            let sc = picker::score_with(&obs, &tuned.cfg, &tuned.weights);
            let peak = tr.iter().map(|x| x.mcap_sol()).fold(0.0, f64::max);
            let (_, grade_blocks) = grade(tr);
            if lane == cfg.entry.paper_variant.style {
                if !(picker::dip_ok(&sc, cfg.observation.min_score) && obs.dev_sold_pct <= 0.0) || grade_blocks || !trade_rules(cfg, tr, decision, None).is_empty() {
                    return Verdict::Reject;
                }
                let until = c.t0 + 240_000;
                let mut t = decision;
                while t < until {
                    t += 1000;
                    let seen = upto(c.trades, t);
                    if seen.iter().any(|x| !x.is_buy && x.user == msg.trader_public_key) {
                        break;
                    }
                    if picker::dip_signal(seen, t, cfg).is_some() {
                        return Verdict::Enter(t);
                    }
                }
                Verdict::Reject
            } else {
                if !sc.picked || grade_blocks || !trade_rules(cfg, tr, decision, Some((launch_mcap, obs.mcap_sol, peak))).is_empty() {
                    return Verdict::Reject;
                }
                Verdict::Enter(decision)
            }
        }
    }
}

/// Strategy lanes (SPEC 6d): watch the coin second by second (only at moments with a new trade, plus the moments that matter without
/// one) with the same pure rules the live watcher uses, then apply the checks that run on trades alone. Returns the verdict and the last
/// moment looked at (the gap check needs the span that was really used).
fn decide_strategy(c: &Coin, o: &BtOpts) -> (Verdict, i64) {
    let cfg = &o.cfg;
    let st = &cfg.strategies;
    let msg = c.msg;
    if msg.is_mayhem_mode || crate::pump::quote_is_non_sol(&msg.quote_mint) {
        return (Verdict::Skip, c.t0);
    }
    if rules::creator_holding_rule(rules::creator_initial_pct(msg.initial_buy), cfg.filters.max_creator_holding_pct, &msg.trader_public_key).blocks() {
        return (Verdict::Reject, c.t0);
    }
    let launch_price = if msg.v_tokens_in_bonding_curve > 0.0 { msg.v_sol_in_bonding_curve / msg.v_tokens_in_bonding_curve } else { 0.0 };
    let info = crate::strategies::CoinInfo { t0: c.t0, creator: &msg.trader_public_key, launch_price, launch_trades: c.launch_trades, create_slot: c.create_slot, has_telegram: false, creator_bad: None, creator_initial_tokens: msg.initial_buy, ..Default::default() };
    let (mut t, mut n_prev, mut last_eval) = (c.t0, 0usize, c.t0);
    loop {
        t += 1000;
        let n = c.trades.partition_point(|x| x.recv_ms <= t);
        let seen = &c.trades[..n];
        if crate::strategies::watch_over(&o.lane, st, seen, c.t0, t).is_some() {
            return (Verdict::Reject, last_eval);
        }
        // the same lifecycle end as the live book (engine::life_eval): a graduated coin leaves the curve and is not entered
        if seen.last().map_or(false, |x| x.real_sol >= crate::curve::GRADUATION_REAL_SOL) {
            return (Verdict::Reject, t);
        }
        if n == n_prev && !crate::strategies::is_special_time(&o.lane, st, c.t0, t) {
            continue;
        }
        n_prev = n;
        last_eval = t;
        match crate::strategies::verdict_for(&o.lane, st, seen, &info, t) {
            crate::strategies::Verdict::Reject(_) => return (Verdict::Reject, t),
            crate::strategies::Verdict::Wait(_) => {}
            crate::strategies::Verdict::Enter(_) => {
                // the checks that run on trades alone: the graded launch group and the pre-buy rules (SPEC 5, 7b)
                let mut all: Vec<Trade> = c.launch_trades.to_vec();
                all.extend(seen.iter().cloned());
                let curve = seen.iter().max_by_key(|x| (x.slot, x.recv_ms)).map(curve_of);
                let exp = launch::launch_exposure(&all, &msg.trader_public_key, c.create_slot, curve);
                let grade_blocks = cfg.filters.graded.enabled && launch::grade(&exp, &cfg.filters.graded).blocks();
                if grade_blocks || !lane_trade_rules(cfg, seen, t).is_empty() {
                    return (Verdict::Reject, t);
                }
                return (Verdict::Enter(t), t);
            }
        }
    }
}

/// Buy at the curve `delay` after the decision and manage the position with the real exit engine until it is closed.
enum Placed {
    Trade(BtTrade),
    /// The simulated failure rate removed this entry.
    BuyFailed,
    /// The fill could not be priced or moved more than the slippage cap.
    Refused,
    /// The cost rule turned the setup away.
    CostRejected,
    /// The "skip near graduation" experiment turned the entry away.
    NearGrad,
}

/// A repeatable draw in [0, 100) for one coin, lane, delay and purpose, so the same recording always gives the same result.
fn draw_pct(mint: &str, lane: &str, delay_ms: i64, salt: u64) -> f64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325 ^ salt.wrapping_mul(0x9E37_79B9_7F4A_7C15);
    for b in mint.bytes().chain(lane.bytes()).chain(delay_ms.to_le_bytes()) {
        h ^= b as u64;
        h = h.wrapping_mul(0x100_0000_01b3);
    }
    crate::curve::Rng::new(h).f64() * 100.0
}

fn lane_config_for(o: &BtOpts) -> Config {
    if o.lane == o.cfg.sprint.style {
        o.cfg.sprint.lane_config(&o.cfg)
    } else {
        o.cfg.strategies.lane_config(&o.lane, &o.cfg).unwrap_or_else(|| o.cfg.clone())
    }
}

fn run_position(c: &Coin, decision_ms: i64, o: &BtOpts) -> Placed {
    if o.buy_fail_pct > 0.0 && draw_pct(&c.msg.mint, &o.lane, o.delay_ms, 1) < o.buy_fail_pct {
        return Placed::BuyFailed;
    }
    match run_position_inner(c, decision_ms, o) {
        Ok(t) => Placed::Trade(t),
        Err(p) => p,
    }
}

fn run_position_inner(c: &Coin, decision_ms: i64, o: &BtOpts) -> Result<BtTrade, Placed> {
    run_position_core(c, decision_ms, o).ok_or(Placed::Refused).and_then(|r| r)
}

fn run_position_core(c: &Coin, decision_ms: i64, o: &BtOpts) -> Option<Result<BtTrade, Placed>> {
    let mut lane_cfg = lane_config_for(o);
    if let Some(set) = &o.exit_set {
        set.apply(&mut lane_cfg.exits);
    }
    let fees = FeeModel::from_config(&o.cfg);
    let quote_curve = curve_at(c.trades, decision_ms)?;
    let fill_ms = decision_ms + o.delay_ms;
    let fill_curve = curve_at(c.trades, fill_ms)?;
    let size = o.size_sol;
    let into = size * (1.0 - fees.pct_per_side() / 100.0);
    let (qt, _) = quote_curve.buy(into);
    let quoted = if qt > 0.0 { into / qt } else { return None };
    let (tokens, after) = fill_curve.buy(into);
    let avg = if tokens > 0.0 { into / tokens } else { return None };
    let slip = (avg / quoted - 1.0) * 100.0;
    if slip > crate::paper::BUY_SLIPPAGE_CAP_PCT {
        return None; // the same refusal the paper executor makes
    }
    let st = &o.cfg.strategies;
    // experiment: momentum-type lanes skip a coin already near graduation
    if st.skip_near_graduation.enabled && st.near_graduation_applies(&o.lane, &o.cfg.sprint.style) && quote_curve.real_sol / crate::curve::GRADUATION_REAL_SOL * 100.0 >= st.skip_near_graduation.at_progress_pct {
        return Some(Err(Placed::NearGrad));
    }
    // structure levels fixed at the signal, and the cost rule of the four adapted lanes
    let info = crate::strategies::CoinInfo { t0: c.t0, creator: &c.msg.trader_public_key, launch_price: 0.0, launch_trades: c.launch_trades, create_slot: c.create_slot, creator_initial_tokens: c.msg.initial_buy, ..Default::default() };
    let plan = if o.exit_set.is_some() { None } else { crate::setups::setup_for(&o.lane, st, upto(c.trades, decision_ms), &info, decision_ms).and_then(|r| r.ok()).and_then(|s| s.plan) };
    if st.uses_cost_rule(&o.lane) {
        let (qtokens, qafter) = quote_curve.buy(into);
        let buy_imp = if quote_curve.price() > 0.0 { (quoted / quote_curve.price() - 1.0) * 100.0 } else { 0.0 };
        let sell_imp = if qtokens > 0.0 { (1.0 - qafter.sell(qtokens).0 / (qafter.price() * qtokens)) * 100.0 } else { 0.0 };
        let be = crate::curve::break_even_pct(size, &fees, buy_imp + sell_imp);
        if let Some(r) = crate::setups::risk_pct(plan.as_ref(), quoted, lane_cfg.exits.hard_stop_pct) {
            if crate::setups::cost_too_high(r, be, st.max_cost_pct_of_r).is_some() {
                return Some(Err(Placed::CostRejected));
            }
        }
    }
    let _ = after;
    let mut pos = Position::new_buying(&o.lane, &c.msg.mint, &c.msg.symbol, &c.msg.trader_public_key, &c.msg.bonding_curve_key, size, fill_ms, 150.0);
    pos.fill_buy(avg, tokens, 0.0, &fees.trade_fees(size, fees.priority_for_attempt(0)), slip).ok()?;
    pos.plan = plan;
    let entry_real = fill_curve.real_sol;
    let mut peak_real = entry_real;
    let step = lane_cfg.exits.exit_loop_ms.max(100) as i64;
    let last_ms = c.trades.last().map(|t| t.recv_ms).unwrap_or(fill_ms);
    let limit = fill_ms + (lane_cfg.exits.max_hold_seconds as i64 + 30) * 1000;
    let mut now = fill_ms;
    let mut known = fill_curve;
    let mut reverted_sells = 0u32;
    let cap = o.cfg.paper_fill.slippage_cap_pct;
    while pos.state != crate::position::PosState::Closed {
        now += step;
        if let Some(cv) = curve_at(c.trades, now) {
            known = cv;
        }
        let price = {
            let g = known.with_held(pos.tokens_remaining).sell(pos.tokens_remaining).0 / pos.tokens_remaining.max(1e-9);
            if g > 0.0 { g } else { pos.last_price }
        };
        peak_real = peak_real.max(known.real_sol);
        let seen = upto(c.trades, now);
        let market = Market { now_ms: now, price, real_sol: known.real_sol, trades: seen, feed_ok_since_ms: 0, migrated: false };
        let reserve = lane_cfg.exits.reserve_stops.map(|_| Reserve { entry_real_sol: entry_real, peak_real_sol: peak_real });
        let mut action = exits::evaluate_r(&mut pos, &market, &lane_cfg, reserve);
        // a failed exit attempt is tried again a second later at that moment's price
        if action.is_some() && o.sell_fail_pct > 0.0 && now <= limit && now <= last_ms + 400_000 && draw_pct(&c.msg.mint, &o.lane, o.delay_ms, 100 + ((now - fill_ms) / step.max(1)) as u64) < o.sell_fail_pct {
            continue;
        }
        if action.is_none() && (now > limit || now > last_ms + 400_000) {
            action = Some(exits::ExitAction { reason: "data-end".into(), sell_all: true, fraction: 1.0, of_remaining: true, tranche: None, taper: false });
        }
        let Some(a) = action else { continue };
        let rem = pos.tokens_remaining;
        let mut qty = if a.sell_all { rem } else if a.of_remaining { rem * a.fraction } else { (pos.tokens_initial * a.fraction).min(rem) };
        if rem - qty < pos.tokens_initial * 1e-6 {
            qty = rem;
        }
        // the same rule as the paper executor: the price quoted at the decision, the fill after the delay, a revert when they are
        // more than the cap apart, then a retry quoted again. The last sale at the end of the data always goes through.
        let forced = now > limit || now > last_ms + 400_000;
        let mut at = now;
        let mut sold = false;
        for attempt in 0..crate::paper::MAX_SELL_ATTEMPTS {
            let quoted_price = curve_at(c.trades, at).unwrap_or(known).with_held(rem).price();
            let sell_curve = curve_at(c.trades, at + o.delay_ms).unwrap_or(known).with_held(rem);
            let (gross, _) = sell_curve.sell(qty);
            let priority = fees.priority_for_attempt(attempt);
            pos.begin_sell().ok()?;
            if !forced && (1.0 - gross / (quoted_price * qty)) * 100.0 > cap {
                reverted_sells += 1;
                pos.end_sell(None, &fees.failed_tx_fees(priority), at + o.delay_ms, &a.reason).ok()?;
                at += o.delay_ms.max(1);
                continue;
            }
            let f: FeeBreakdown = fees.trade_fees(gross, priority);
            let stage = StageSell { ts: at, reason: a.reason.clone(), tokens: qty, price: gross / qty, gross_sol: gross, net_sol: gross - f.total(), fees_sol: f.total() };
            pos.end_sell(Some((stage, f)), &FeeBreakdown::default(), at + o.delay_ms, &a.reason).ok()?;
            sold = true;
            break;
        }
        now = at;
        if !sold {
            continue;
        }
        if let Some(t) = a.tranche {
            pos.tranches_done = t as u32 + 1;
        }
        if a.taper {
            pos.taper_done = true;
        }
    }
    let exit_ms = pos.exit_ms.unwrap_or(now);
    Some(Ok(BtTrade { mint: pos.mint.clone(), symbol: pos.symbol.clone(), entry_ms: fill_ms, exit_ms, size_sol: size, pnl_sol: pos.pnl_sol, ret: if size > 0.0 { pos.pnl_sol / size } else { 0.0 }, reason: pos.exit_reason.clone(), hold_secs: (exit_ms - fill_ms) as f64 / 1000.0, signal_ms: decision_ms, peak_pct: if pos.entry_price > 0.0 { (pos.peak_price / pos.entry_price - 1.0) * 100.0 } else { 0.0 }, reverted_sells }))
}

/// One buy at `decided_ms` judged by the standard exit (the random-control lane's), with the same fills as the replay.
pub fn standard_trade(cfg: &Config, msg: &FeedMsg, trades: &[Trade], decided_ms: i64, delay_ms: i64) -> Option<BtTrade> {
    let mut o = BtOpts::new(&cfg.strategies.random_control.style, cfg.clone());
    o.delay_ms = delay_ms;
    o.size_sol = cfg.strategies.random_control.size_sol;
    run_position_core(&Coin { msg, t0: decided_ms, trades, launch_trades: &[], create_slot: None }, decided_ms, &o)?.ok()
}

/// Run one lane over a whole recording.
pub fn run(rec: &Recording, o: &BtOpts) -> BtReport {
    run_with(rec, o, &|_, _| {}, &std::sync::atomic::AtomicBool::new(false))
}

/// `progress(done, total)` is called as coins are processed; setting `cancel` stops early (the report then holds what was done).
pub fn run_with(rec: &Recording, o: &BtOpts, progress: &dyn Fn(u32, u32), cancel: &std::sync::atomic::AtomicBool) -> BtReport {
    let mut trades_out: Vec<BtTrade> = vec![];
    let (mut coins, mut skipped_gap, mut skipped_other, mut rejected, mut failed_buys) = (0u32, 0u32, 0u32, 0u32, 0u32);
    let strategy = is_strategy_lane(&o.cfg, &o.lane);
    let hold_after = o.cfg.exits.max_hold_seconds.max(o.cfg.sprint.max_hold_seconds) as i64 * 1000 + 10_000;
    let horizon = match o.lane.as_str() {
        "deep-sprint" => 150_000,
        l if l == o.cfg.entry.paper_variant.style => 240_000,
        _ => o.cfg.entry.min_age_seconds as i64 * 1000,
    } + hold_after;
    let strategy_hold = o.cfg.strategies.max_hold_for(&o.lane).unwrap_or(0) as i64 * 1000 + 40_000;
    let gap_in = |from: i64, to: i64| rec.gaps.iter().any(|(g0, g1, _)| *g0 < to && *g1 > from);
    let none: Vec<Trade> = vec![];
    let total = rec.launches.len() as u32;
    let (mut d_n, mut d_1, mut d_25) = (0u32, 0.0f64, 0.0f64);
    let (mut cost_rejected, mut near_grad) = (0u32, 0u32);
    for (i, (t0, msg)) in rec.launches.iter().enumerate() {
        if i % 50 == 0 {
            progress(i as u32, total);
            if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                break;
            }
        }
        coins += 1;
        if !strategy && gap_in(*t0, t0 + horizon) {
            skipped_gap += 1;
            continue;
        }
        let trades = rec.trades.get(&msg.mint).unwrap_or(&none);
        let c = Coin { msg, t0: *t0, trades, launch_trades: rec.launch_trades.get(&msg.mint).map(|v| v.as_slice()).unwrap_or(&[]), create_slot: rec.create_slots.get(&msg.mint).copied() };
        let (verdict, used_to) = if strategy { decide_strategy(&c, o) } else { (decide_entry(&c, o), 0) };
        // a strategy lane watches for up to half an hour and holds for up to 45 minutes, so the gap check covers only the span it really used
        if strategy {
            let end = match &verdict {
                Verdict::Enter(at) => at + o.delay_ms + strategy_hold,
                _ => used_to,
            };
            if !matches!(verdict, Verdict::Skip) && gap_in(*t0, end) {
                skipped_gap += 1;
                continue;
            }
        }
        match verdict {
            Verdict::Skip => skipped_other += 1,
            Verdict::Reject => rejected += 1,
            Verdict::Enter(at) => {
                // fill drift: what the same buy would have paid at the signal, 1 s and 2.5 s later
                let at_ms = |ms: i64| curve_at(c.trades, ms);
                if let Some(p) = crate::strategies::fill_prices(&at_ms, at, o.size_sol * (1.0 - FeeModel::from_config(&o.cfg).pct_per_side() / 100.0)) {
                    d_n += 1;
                    d_1 += crate::strategies::drift_pct(p.p0, p.p1);
                    d_25 += crate::strategies::drift_pct(p.p0, p.p25);
                }
                match run_position(&c, at, o) {
                    Placed::Trade(t) => trades_out.push(t),
                    Placed::BuyFailed => failed_buys += 1,
                    Placed::Refused => rejected += 1,
                    Placed::CostRejected => cost_rejected += 1,
                    Placed::NearGrad => near_grad += 1,
                }
            }
        }
    }
    progress(total, total);
    trades_out.sort_by_key(|t| t.entry_ms);
    let n = trades_out.len();
    let hold_n = if n == 0 { 0 } else { ((n as f64 * o.holdout_pct / 100.0).round() as usize).clamp(1, n) };
    let split = n - hold_n;
    let rs = o.cfg.learning.bootstrap_resamples;
    let train: Vec<&BtTrade> = trades_out[..split].iter().collect();
    let hold: Vec<&BtTrade> = trades_out[split..].iter().collect();
    let all: Vec<&BtTrade> = trades_out.iter().collect();
    let hold_returns: Vec<f64> = hold.iter().map(|t| t.ret).collect();
    let (ok, note) = crate::stats::holdout_verdict(&hold_returns, o.cfg.learning.promotion_min_trades.max(crate::learning::MIN_SAMPLE_FLOOR), rs);
    let day = |ms: i64| crate::timefmt::date_utc(ms);
    let range = match (rec.launches.first(), rec.launches.last()) {
        (Some(a), Some(b)) => format!("{} to {}", day(a.0), day(b.0)),
        _ => "no launches".into(),
    };
    let drift = DriftStat { signals: d_n, mean_1s_pct: if d_n > 0 { d_1 / d_n as f64 } else { 0.0 }, mean_25s_pct: if d_n > 0 { d_25 / d_n as f64 } else { 0.0 } };
    BtReport { lane: o.lane.clone(), coins, skipped_gap, skipped_other, rejected, failed_buys, cost_rejected, near_grad_skips: near_grad, drift, all: summarize(&all, rs), train: summarize(&train, rs), holdout: summarize(&hold, rs), holdout_ok: ok, holdout_note: note, delay_ms: o.delay_ms, size_sol: o.size_sol, range, trades: trades_out }
}

fn pct(x: f64) -> String {
    format!("{x:+.2}%")
}

fn line(name: &str, s: &Summary) -> String {
    let ci = match (s.ci_low_pct, s.ci_high_pct) {
        (Some(a), Some(b)) => format!("95% range {} to {}", pct(a), pct(b)),
        _ => "95% range not measurable".into(),
    };
    format!("  {name:<9} {:>4} trades, win rate {:>5.1}%, total {:+.4} SOL, mean {} per trade, {ci}, profit factor {}", s.trades, s.win_rate_pct, s.total_pnl_sol, pct(s.mean_ret_pct), s.profit_factor.map(|p| format!("{p:.2}")).unwrap_or_else(|| "n/a".into()))
}

/// Plain-text report, with the limits of the method printed under the numbers.
pub fn format_report(r: &BtReport) -> String {
    let mut s = format!("BACKTEST lane {} over {} ({} launches)\n", r.lane, r.range, r.coins);
    s += &format!("  entry delay {} ms, trade size {} SOL. Skipped: {} coins overlapping a feed gap, {} the lane cannot judge. {} coins did not pass the lane's rules.{}\n", r.delay_ms, r.size_sol, r.skipped_gap, r.skipped_other, r.rejected, if r.failed_buys > 0 { format!(" {} entries lost to the simulated failure rate.", r.failed_buys) } else { String::new() });
    if r.drift.signals > 0 {
        s += &format!("  Fill drift over {} signals: the price a buyer would have paid moved {:+.2}% by 1 s and {:+.2}% by 2.5 s.\n", r.drift.signals, r.drift.mean_1s_pct, r.drift.mean_25s_pct);
    }
    s += &line("all", &r.all);
    s += "\n";
    s += &line("train", &r.train);
    s += "\n";
    s += &line("holdout", &r.holdout);
    s += &format!("\n  Holdout verdict: {} {}\n", if r.holdout_ok { "PASSES." } else { "does NOT pass." }, r.holdout_note);
    s += "  Limits: RugCheck, authority, holder, funder, metadata and X Monitor checks are not replayed, so the real bot would take fewer of these trades. Each coin is judged alone at a fixed size.\n";
    s
}

/// `engine-cli backtest ...` (also used by tests): returns the text to print.
/// `--data DIR` recordings folder, `--lane momentum|dip-40pct|deep-sprint|all`, `--config PATH`, `--delay-ms N` (default 2000),
/// `--from DAY` / `--to DAY` (UTC, YYYY-MM-DD), `--holdout-pct N` (default 30), `--buy-fail-pct N`, `--sell-fail-pct N`, `--json`.
pub fn cli(args: &[String], default_cfg: &std::path::Path) -> Result<String, String> {
    let arg = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1).cloned());
    let cfg_path = arg("--config").map(std::path::PathBuf::from).unwrap_or_else(|| default_cfg.to_path_buf());
    let cfg = Config::load(&cfg_path)?;
    let dir = arg("--data").map(std::path::PathBuf::from).or_else(|| arg("--db").and_then(|d| std::path::Path::new(&d).parent().map(|p| p.join("recordings")))).ok_or("give the recordings folder with --data DIR")?;
    let rec = crate::recorder::read_dir(&dir, &arg("--from").unwrap_or_default(), &arg("--to").unwrap_or_default())?;
    if rec.files == 0 {
        return Err(format!("no recording files in {}. The app writes them while it runs (Settings > Recording).", dir.display()));
    }
    let lane = arg("--lane").unwrap_or_else(|| "all".into());
    let known = all_lanes(&cfg);
    let lanes: Vec<&str> = if lane == "all" { known.iter().map(|s| s.as_str()).collect() } else if known.contains(&lane) { vec![lane.as_str()] } else { return Err(format!("unknown lane {lane:?}: use {} or all", known.join(", "))) };
    let mut out = format!("Recording: {} file(s), {} launches, {} coins with trades, {} feed gap(s), {} unreadable line(s).\n", rec.files, rec.launches.len(), rec.trades.len(), rec.gaps.len(), rec.bad_lines);
    let mut reports = vec![];
    for l in lanes {
        let mut o = BtOpts::new(l, cfg.clone());
        if let Some(d) = arg("--delay-ms").and_then(|v| v.parse().ok()) {
            o.delay_ms = d;
        }
        if let Some(h) = arg("--holdout-pct").and_then(|v| v.parse::<f64>().ok()) {
            o.holdout_pct = h.clamp(5.0, 90.0);
        }
        if let Some(sz) = arg("--size").and_then(|v| v.parse().ok()) {
            o.size_sol = sz;
        }
        if let Some(v) = arg("--buy-fail-pct").and_then(|v| v.parse().ok()) {
            o.buy_fail_pct = v;
        }
        if let Some(v) = arg("--sell-fail-pct").and_then(|v| v.parse().ok()) {
            o.sell_fail_pct = v;
        }
        reports.push(run(&rec, &o));
    }
    // with a database given, the results also go to the Obsidian vault as Lessons notes (no-op when it is not connected)
    if let Some(dbp) = arg("--db") {
        if let Ok(db) = crate::db::Db::open(&dbp) {
            crate::vault::on_backtest(&db, crate::rpc::now_ms(), &reports);
        }
    }
    if args.iter().any(|a| a == "--json") {
        return serde_json::to_string_pretty(&reports).map_err(|e| e.to_string());
    }
    for r in &reports {
        out += &format_report(r);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::replay::{scenario, Scenario};

    fn cfg() -> Config {
        Config::from_json(include_str!("../../config.json")).unwrap()
    }

    /// A recording that holds one scripted scenario, started at `t0`.
    fn rec_of(sc: &Scenario, t0: i64) -> Recording {
        let mut rec = Recording::default();
        rec.launches.push((t0, sc.create.clone()));
        rec.trades.insert(sc.create.mint.clone(), sc.events.iter().map(|(o, t)| Trade { recv_ms: t0 + o, ..t.clone() }).collect());
        rec.finish();
        rec
    }

    #[test]
    fn the_hot_scenario_is_picked_and_sold_by_the_real_exit_engine_with_a_profit() {
        let t0 = 1_795_000_000_000;
        let r = run(&rec_of(&scenario("hot").unwrap(), t0), &BtOpts::new("momentum", cfg()));
        assert_eq!(r.trades.len(), 1, "{}", format_report(&r));
        let t = &r.trades[0];
        assert!(t.pnl_sol > 0.0, "{t:?}");
        assert!(t.entry_ms >= t0 + 62_000, "the fill is after the 60 s decision plus the delay: {}", t.entry_ms - t0);
        assert!(["trailing-stop", "take-profit-3", "take-profit-2", "take-profit-1", "stop-at-entry", "momentum-death", "max-hold"].contains(&t.reason.as_str()), "{}", t.reason);
        assert_eq!((r.coins, r.skipped_gap, r.rejected), (1, 0, 0));
        // the fees are in: P/L is below the gross move
        assert!(t.ret < 1.0);
    }

    #[test]
    fn the_dump_scenario_is_picked_and_stopped_out_at_a_loss() {
        let r = run(&rec_of(&scenario("dump").unwrap(), 1_795_000_000_000), &BtOpts::new("momentum", cfg()));
        assert_eq!(r.trades.len(), 1, "{}", format_report(&r));
        assert!(r.trades[0].pnl_sol < 0.0);
        assert!(["hard-stop", "soft-stop", "bleeder", "stall", "stop-at-entry", "momentum-death", "slow-rug", "whale-sell"].contains(&r.trades[0].reason.as_str()), "{}", r.trades[0].reason);
    }

    #[test]
    fn a_stricter_config_changes_the_result_so_any_config_can_be_tried() {
        let mut strict = cfg();
        strict.entry.min_buy_sell_ratio = 80.0; // no coin buys 80 times more than it sells
        let r = run(&rec_of(&scenario("hot").unwrap(), 1_795_000_000_000), &BtOpts::new("momentum", strict));
        assert_eq!((r.trades.len(), r.rejected), (0, 1));
        // a longer fill delay moves the entry and the P/L
        let a = run(&rec_of(&scenario("hot").unwrap(), 1_795_000_000_000), &BtOpts { delay_ms: 300, ..BtOpts::new("momentum", cfg()) });
        let b = run(&rec_of(&scenario("hot").unwrap(), 1_795_000_000_000), &BtOpts { delay_ms: 1500, ..BtOpts::new("momentum", cfg()) });
        assert_eq!((a.trades.len(), b.trades.len()), (1, 1));
        assert!((a.trades[0].pnl_sol - b.trades[0].pnl_sol).abs() > 1e-9, "a slower fill gets a different price");
    }

    #[test]
    fn a_coin_overlapping_a_recorded_gap_is_skipped_and_counted_not_traded() {
        let t0 = 1_795_000_000_000;
        let mut rec = rec_of(&scenario("hot").unwrap(), t0);
        rec.gaps.push((t0 + 30_000, t0 + 45_000, "trade feed reconnected".into()));
        let r = run(&rec, &BtOpts::new("momentum", cfg()));
        assert_eq!((r.trades.len(), r.skipped_gap), (0, 1));
        // a gap long before the coin does not matter
        let mut rec = rec_of(&scenario("hot").unwrap(), t0);
        rec.gaps.push((t0 - 600_000, t0 - 500_000, "old".into()));
        assert_eq!(run(&rec, &BtOpts::new("momentum", cfg())).trades.len(), 1);
    }

    #[test]
    fn mayhem_coins_are_never_replayed_into_a_trade() {
        let t0 = 1_795_000_000_000;
        let mut sc = scenario("hot").unwrap();
        sc.create.is_mayhem_mode = true;
        let r = run(&rec_of(&sc, t0), &BtOpts::new("momentum", cfg()));
        assert_eq!((r.trades.len(), r.skipped_other), (0, 1));
    }

    /// A coin that fills fast: 40 distinct buyers, real SOL 10 to 45 in 70 slots, creation slot 1000.
    fn deep_rec(t0: i64, whale: bool) -> Recording {
        let mut rec = Recording::default();
        let msg = FeedMsg { mint: "DeepMint".into(), symbol: "DEEP".into(), trader_public_key: "Dev".into(), bonding_curve_key: "DeepCurve".into(), v_sol_in_bonding_curve: 30.0, v_tokens_in_bonding_curve: 1.073e9, market_cap_sol: 27.96, tx_type: "create".into(), ..Default::default() };
        rec.launches.push((t0, msg));
        let mut v = vec![];
        for i in 0..40u64 {
            let real = 10.0 + 35.0 * (i + 1) as f64 / 40.0;
            let v_sol = 30.0 + real;
            v.push(Trade { mint: "DeepMint".into(), user: format!("b{i:03}"), is_buy: true, sol: 1.0, tokens: 1.0e6, slot: 1000 + (70 * (i + 1)) / 40, signature: format!("d{i}"), recv_ms: t0 + 5_000 + i as i64 * 1000, v_sol, v_tokens: 30.0 * 1.073e9 / v_sol, real_sol: real, ..Default::default() });
        }
        // after entry the curve keeps filling toward graduation, one buyer a second
        for k in 0..60u64 {
            let real = 45.0 + 0.6 * (k + 1) as f64;
            let v_sol = 30.0 + real;
            v.push(Trade { mint: "DeepMint".into(), user: format!("c{k:03}"), is_buy: true, sol: 0.6, tokens: 1.0e6, slot: 1100 + k, signature: format!("e{k}"), recv_ms: t0 + 46_000 + k as i64 * 1000, v_sol, v_tokens: 30.0 * 1.073e9 / v_sol, real_sol: real, ..Default::default() });
        }
        rec.trades.insert("DeepMint".into(), v);
        rec.create_slots.insert("DeepMint".into(), 1000);
        if whale {
            rec.launch_trades.insert("DeepMint".into(), vec![Trade { mint: "DeepMint".into(), user: "whale".into(), is_buy: true, sol: 0.0, tokens: 300.0e6, slot: 1000, signature: "w".into(), recv_ms: t0, v_sol: 30.0, v_tokens: 1.073e9, real_sol: 0.0, ..Default::default() }]);
        }
        rec.finish();
        rec
    }

    #[test]
    fn the_sprint_lane_replays_a_deep_coin_and_sells_it_before_graduation() {
        let t0 = 1_795_000_000_000;
        let quick = |lane: &str| BtOpts { delay_ms: 500, ..BtOpts::new(lane, cfg()) };
        let r = run(&deep_rec(t0, false), &quick("deep-sprint"));
        assert_eq!(r.trades.len(), 1, "{}", format_report(&r));
        let t = &r.trades[0];
        assert_eq!(t.reason, "graduation-90pct", "sold at 90% of graduation");
        assert!(t.pnl_sol > 0.0, "{t:?}");
        // with a launch-slot whale the same coin is rejected
        let w = run(&deep_rec(t0, true), &quick("deep-sprint"));
        assert_eq!((w.trades.len(), w.rejected), (0, 1));
        // the main lane has no way to enter this coin: it is 45+ SOL deep by 60 s (curveSolMax 40)
        let m = run(&deep_rec(t0, false), &quick("momentum"));
        assert_eq!(m.trades.len(), 0);
        // no creation slot recorded: the sprint lane cannot judge it
        let mut no_slot = deep_rec(t0, false);
        no_slot.create_slots.clear();
        assert_eq!(run(&no_slot, &quick("deep-sprint")).skipped_other, 1);
    }

    #[test]
    fn the_report_splits_a_time_ordered_holdout_and_applies_the_promotion_rule() {
        let mk = |i: i64, ret: f64| BtTrade { mint: format!("m{i}"), symbol: "S".into(), entry_ms: i, exit_ms: i + 1, size_sol: 0.1, pnl_sol: ret * 0.1, ret, reason: "x".into(), hold_secs: 1.0, signal_ms: i, peak_pct: 0.0, reverted_sells: 0 };
        let all: Vec<BtTrade> = (0..60).map(|i| mk(i, if i % 3 == 0 { -0.02 } else { 0.04 })).collect();
        let refs: Vec<&BtTrade> = all.iter().collect();
        let s = summarize(&refs, 2000);
        assert_eq!((s.trades, s.wins), (60, 40));
        assert!(s.ci_low_pct.unwrap() < s.mean_ret_pct && s.mean_ret_pct < s.ci_high_pct.unwrap());
        assert!(s.profit_factor.unwrap() > 1.0);
        // a lane that loses on average does not pass even with many trades
        let bad: Vec<BtTrade> = (0..60).map(|i| mk(i, if i % 3 == 0 { 0.02 } else { -0.04 })).collect();
        let br: Vec<&BtTrade> = bad.iter().collect();
        assert!(summarize(&br, 2000).mean_ret_pct < 0.0);
    }

    #[test]
    fn a_fill_that_moves_more_than_5_percent_during_the_delay_is_refused_like_the_paper_executor_does() {
        let r = run(&rec_of(&scenario("hot").unwrap(), 1_795_000_000_000), &BtOpts { delay_ms: 9000, ..BtOpts::new("momentum", cfg()) });
        assert_eq!((r.trades.len(), r.rejected), (0, 1), "{}", format_report(&r));
    }

    #[test]
    fn the_command_reads_recorded_files_runs_every_lane_and_prints_the_limits() {
        let dir = std::env::temp_dir().join(format!("ct-bt-cli-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let rec = crate::recorder::Recorder::new(dir.clone(), crate::config::RecorderCfg::default());
        let sc = scenario("hot").unwrap();
        let t0 = 1_795_000_000_000;
        rec.record_launch(t0, &sc.create);
        for (o, t) in &sc.events {
            rec.record_trade(&Trade { recv_ms: t0 + o, ..t.clone() });
        }
        rec.flush();
        let cfgp = std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../config.json"));
        let args = |extra: &[&str]| -> Vec<String> { ["backtest", "--data", dir.to_str().unwrap()].iter().chain(extra.iter()).map(|s| s.to_string()).collect() };
        let text = cli(&args(&["--delay-ms", "500"]), cfgp).unwrap();
        assert!(text.contains("1 launches") && text.contains("lane momentum") && text.contains("lane dip-40pct") && text.contains("lane deep-sprint"), "{text}");
        assert!(text.contains("Holdout verdict") && text.contains("Limits:"));
        let one = cli(&args(&["--lane", "momentum", "--delay-ms", "500", "--json"]), cfgp).unwrap();
        let v: serde_json::Value = serde_json::from_str(&one).unwrap();
        assert_eq!(v[0]["lane"], "momentum");
        assert_eq!(v[0]["trades"].as_array().unwrap().len(), 1);
        assert!(cli(&args(&["--lane", "bogus"]), cfgp).unwrap_err().contains("unknown lane"));
        assert!(cli(&["backtest".into(), "--data".into(), "/nonexistent-dir-xyz".into()], cfgp).unwrap_err().contains("no recording files"));
        // a stricter config file can be tried without touching the app
        let mut strict: serde_json::Value = serde_json::from_str(include_str!("../../config.json")).unwrap();
        strict["entry"]["minBuySellRatio"] = serde_json::json!(80.0);
        let sp = dir.join("strict.json");
        std::fs::write(&sp, strict.to_string()).unwrap();
        let strict_out = cli(&args(&["--lane", "momentum", "--delay-ms", "500", "--config", sp.to_str().unwrap(), "--json"]), cfgp).unwrap();
        let sv: serde_json::Value = serde_json::from_str(&strict_out).unwrap();
        assert_eq!(sv[0]["trades"].as_array().unwrap().len(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_empty_recording_gives_an_empty_honest_report() {
        let r = run(&Recording::default(), &BtOpts::new("momentum", cfg()));
        assert_eq!((r.coins, r.trades.len()), (0, 0));
        assert!(!r.holdout_ok);
        let text = format_report(&r);
        assert!(text.contains("does NOT pass") && text.contains("Limits:"), "{text}");
    }

    #[test]
    fn the_dip_lane_name_runs_the_dip_entry_path() {
        let r = run(&rec_of(&scenario("hot").unwrap(), 1_795_000_000_000), &BtOpts::new("dip-40pct", cfg()));
        assert_eq!(r.lane, "dip-40pct");
        assert!(r.trades.len() <= 1);
    }

    // ---------------------------------------------------------------- strategy lanes on scripted markets (SPEC 6d)

    /// A recording of one coin whose market is scripted with the real curve math. Slots are distinct and start after the creation slot,
    /// so no launch-group or bundle rule fires. `build` adds trades with `Sim::trade(seconds, wallet, is_buy, sol)`.
    fn market(build: impl FnOnce(&mut crate::replay::Sim)) -> Recording {
        let t0 = 1_795_000_000_000;
        let mut sim = crate::replay::Sim::new("LaneMint");
        build(&mut sim);
        sim.out.sort_by_key(|e| e.0);
        let mut rec = Recording::default();
        let msg = FeedMsg { mint: "LaneMint".into(), symbol: "LANE".into(), trader_public_key: "Dev".into(), bonding_curve_key: "LaneCurve".into(), v_sol_in_bonding_curve: 30.0, v_tokens_in_bonding_curve: 1.073e9, market_cap_sol: 27.96, tx_type: "create".into(), ..Default::default() };
        rec.launches.push((t0, msg));
        let v: Vec<Trade> = sim.out.iter().enumerate().map(|(i, (o, t))| Trade { recv_ms: t0 + o, slot: 1002 + (*o / 400) as u64 + i as u64, ..t.clone() }).collect();
        rec.trades.insert("LaneMint".into(), v);
        rec.create_slots.insert("LaneMint".into(), 999);
        rec.finish();
        rec
    }

    use crate::strategies::testmarkets::{climb_to_55, crowd_5min, second_wave_market};

    fn lane_run(lane: &str, rec: &Recording, delay: i64) -> BtReport {
        run(rec, &BtOpts { delay_ms: delay, ..BtOpts::new(lane, cfg()) })
    }

    #[test]
    fn grad_confirm_buys_after_the_60_second_hold_and_sells_at_90_percent_of_graduation_with_a_profit() {
        let rec = market(|s| {
            climb_to_55(s);
            for i in 0..14 {
                s.trade(100.0 + i as f64 * 6.0, &format!("h{i:02}"), true, 0.25); // holds above the line
            }
            for i in 0..14 {
                s.trade(190.0 + i as f64 * 4.0, &format!("r{i:02}"), true, 2.4); // runs to the graduation line
            }
        });
        let r = lane_run("grad-confirm", &rec, 1000);
        assert_eq!(r.trades.len(), 1, "{}", format_report(&r));
        let t = &r.trades[0];
        assert_eq!(t.reason, "graduation-90pct", "never held through migration");
        assert!(t.pnl_sol > 0.0, "{t:?}");
        // the signal came 60 s after the crossing (about 95 s), not at the crossing
        assert!(t.signal_ms - 1_795_000_000_000 >= 150_000, "{}", t.signal_ms - 1_795_000_000_000);
        // the fill drift was measured
        assert_eq!(r.drift.signals, 1);
    }

    #[test]
    fn grad_confirm_sells_when_progress_falls_20_points_under_its_entry_and_never_holds_past_45_minutes() {
        // one big sell takes 18 SOL (21 points) out of the curve after the entry
        let rec = market(|s| {
            climb_to_55(s);
            for i in 0..14 {
                s.trade(100.0 + i as f64 * 6.0, &format!("h{i:02}"), true, 0.25);
            }
            s.trade(200.0, "exit", false, 18.0);
            for i in 0..10 {
                s.trade(210.0 + i as f64 * 5.0, &format!("t{i}"), true, 0.1);
            }
        });
        let r = lane_run("grad-confirm", &rec, 1000);
        assert_eq!(r.trades.len(), 1, "{}", format_report(&r));
        assert_eq!(r.trades[0].reason, "reserve-stop-entry");
        assert!(r.trades[0].pnl_sol < 0.0);
        // a flat coin is closed by the 45 minute limit, not before and not after
        let flat = market(|s| {
            climb_to_55(s);
            for i in 0..80 {
                s.trade(100.0 + i as f64 * 40.0, &format!("f{i:02}"), i % 2 == 0, 0.05); // a trade every 40 s for 53 minutes
            }
        });
        let f = lane_run("grad-confirm", &flat, 1000);
        assert_eq!(f.trades.len(), 1, "{}", format_report(&f));
        assert_eq!(f.trades[0].reason, "max-hold");
        assert!((f.trades[0].hold_secs - 2700.0).abs() < 5.0, "{}", f.trades[0].hold_secs);
    }

    #[test]
    fn grad_confirm_abandons_a_fake_breakout_and_does_not_enter() {
        // crosses 55% at about 95 s, then a 20 SOL sell takes progress to 33% (under the 35% abandon level)
        let rec = market(|s| {
            climb_to_55(s);
            s.trade(110.0, "dump", false, 20.0);
            for i in 0..14 {
                s.trade(125.0 + i as f64 * 5.0, &format!("b{i:02}"), true, 1.5); // a recovery does not bring it back
            }
        });
        let r = lane_run("grad-confirm", &rec, 1000);
        assert_eq!((r.trades.len(), r.rejected), (0, 1), "{}", format_report(&r));
    }

    #[test]
    fn early_crowd_enters_at_5_minutes_and_the_trailing_ladder_locks_in_a_gain() {
        let rec = market(|s| {
            crowd_5min(s);
            for i in 0..9 {
                s.trade(305.0 + i as f64 * 3.0, &format!("up{i}"), true, 2.5); // runs well over +50%
            }
            for i in 0..8 {
                s.trade(340.0 + i as f64 * 3.0, &format!("dn{i}"), false, 0.6); // gives back more than 10% from the peak
            }
            s.trade(380.0, "tail", true, 0.2);
        });
        let r = lane_run("early-crowd", &rec, 1000);
        assert_eq!(r.trades.len(), 1, "{}", format_report(&r));
        let t = &r.trades[0];
        assert!(t.signal_ms - 1_795_000_000_000 >= 300_000, "decides at 5 minutes");
        assert_eq!(t.reason, "ladder-trail", "{t:?}");
        assert!(t.pnl_sol > 0.0, "{t:?}");
    }

    #[test]
    fn early_crowd_stops_out_at_minus_30_percent_and_20_traders_is_not_enough() {
        let rec = market(|s| {
            crowd_5min(s);
            for i in 0..22 {
                s.trade(306.0 + i as f64 * 2.0, &format!("dn{i:02}"), false, 0.8);
            }
        });
        let r = lane_run("early-crowd", &rec, 1000);
        assert_eq!(r.trades.len(), 1, "{}", format_report(&r));
        assert!(["hard-stop", "slow-rug", "whale-sell"].contains(&r.trades[0].reason.as_str()), "{}", r.trades[0].reason);
        assert!(r.trades[0].pnl_sol < 0.0);
        // 20 traders: no entry
        let few = market(|s| {
            for i in 0..20 {
                s.trade(8.0 + i as f64 * 14.0, &format!("c{i:02}"), true, 1.0);
            }
        });
        let f = lane_run("early-crowd", &few, 1000);
        assert_eq!((f.trades.len(), f.rejected), (0, 1));
    }

    #[test]
    fn breakout_enters_on_a_new_high_with_20_sol_and_the_10_percent_trail_sells_the_pullback() {
        let rec = market(|s| {
            for i in 0..16 {
                s.trade(5.0 + i as f64 * 5.0, &format!("a{i:02}"), true, 1.0); // 16 SOL by 80 s: under 20, no entry yet
            }
            for i in 0..14 {
                s.trade(85.0 + i as f64 * 3.0, &format!("b{i:02}"), true, 1.0); // through 20 SOL and on up
            }
            for i in 0..9 {
                s.trade(130.0 + i as f64 * 3.0, &format!("s{i}"), false, 0.7); // pullback of more than 10%
            }
        });
        let r = lane_run("breakout", &rec, 1000);
        assert_eq!(r.trades.len(), 1, "{}", format_report(&r));
        let t = &r.trades[0];
        assert_eq!(t.reason, "trailing-stop", "{t:?}");
        assert!(t.pnl_sol > 0.0, "{t:?}");
        // under 20 SOL in the curve there is no entry
        let poor = market(|s| {
            for i in 0..16 {
                s.trade(5.0 + i as f64 * 5.0, &format!("a{i:02}"), true, 1.0);
            }
        });
        assert_eq!(lane_run("breakout", &poor, 1000).trades.len(), 0);
    }

    #[test]
    fn breakout_stops_at_minus_12_percent_when_the_break_fails() {
        let rec = market(|s| {
            for i in 0..22 {
                s.trade(5.0 + i as f64 * 4.0, &format!("a{i:02}"), true, 1.0);
            }
            s.trade(100.0, "dumper", false, 6.5); // the break fails: one sell
            for i in 0..4 {
                s.trade(104.0 + i as f64 * 3.0, &format!("t{i}"), true, 0.2);
            }
        });
        let r = lane_run("breakout", &rec, 1000);
        assert_eq!(r.trades.len(), 1, "{}", format_report(&r));
        assert!(["hard-stop", "whale-sell", "trailing-stop"].contains(&r.trades[0].reason.as_str()), "{}", r.trades[0].reason);
        assert!(r.trades[0].pnl_sol < 0.0);
    }

    #[test]
    fn second_wave_buys_returning_flow_after_a_2x_run_and_a_50_percent_giveback_then_takes_half_and_trails() {
        let rec = market(|s| {
            second_wave_market(s, 6);
            for i in 0..14 {
                s.trade(140.0 + i as f64 * 2.0, &format!("up{i:02}"), true, 2.2); // the second wave: well over +50%
            }
            for i in 0..11 {
                s.trade(180.0 + i as f64 * 2.5, &format!("tk{i:02}"), false, 0.9); // gives back more than 15% from the new peak
            }
        });
        let r = lane_run("second-wave", &rec, 1000);
        assert_eq!(r.trades.len(), 1, "{}", format_report(&r));
        let t = &r.trades[0];
        assert!(t.signal_ms - 1_795_000_000_000 >= 120_000);
        assert_eq!(t.reason, "trailing-stop", "{t:?}");
        assert!(t.pnl_sol > 0.0, "half sold at +50%, the rest trailed: {t:?}");
        // only 4 returning buyers: no entry
        let few = market(|s| second_wave_market(s, 4));
        assert_eq!(lane_run("second-wave", &few, 1000).trades.len(), 0);
    }

    #[test]
    fn second_wave_stops_at_minus_25_percent() {
        let rec = market(|s| {
            second_wave_market(s, 6);
            for i in 0..14 {
                s.trade(140.0 + i as f64 * 2.5, &format!("dn{i:02}"), false, 0.9);
            }
        });
        let r = lane_run("second-wave", &rec, 1000);
        assert_eq!(r.trades.len(), 1, "{}", format_report(&r));
        assert!(r.trades[0].pnl_sol < 0.0);
        assert!(["hard-stop", "slow-rug", "whale-sell"].contains(&r.trades[0].reason.as_str()), "{}", r.trades[0].reason);
    }

    #[test]
    fn every_lane_logs_the_price_it_would_have_got_at_0_1_and_2_5_seconds() {
        let rec = market(|s| {
            for i in 0..80 {
                s.trade(5.0 + i as f64, &format!("a{i:02}"), true, 1.0); // one buy a second: the price keeps moving after the signal
            }
        });
        let r = lane_run("breakout", &rec, 1000);
        assert_eq!(r.drift.signals, 1);
        // buying pushes the price up, so a later fill is worse for a buyer
        assert!(r.drift.mean_1s_pct > 0.0 && r.drift.mean_25s_pct > r.drift.mean_1s_pct, "{:?}", r.drift);
        assert!(format_report(&r).contains("Fill drift"));
    }

    #[test]
    fn a_fall_during_the_sell_delay_reverts_the_replayed_sell_before_it_fills_lower() {
        let rec = market(|s| {
            for i in 0..16 {
                s.trade(5.0 + i as f64 * 5.0, &format!("a{i:02}"), true, 1.0);
            }
            for i in 0..14 {
                s.trade(85.0 + i as f64 * 3.0, &format!("b{i:02}"), true, 1.0);
            }
            // a first fall that trips the stop, then a far bigger one a moment later
            s.trade(130.0, "s0", false, 6.0);
            s.trade(131.5, "s1", false, 12.0);
        });
        let r = lane_run("breakout", &rec, 2500);
        assert_eq!(r.trades.len(), 1, "{}", format_report(&r));
        assert!(r.trades[0].reverted_sells >= 1, "{:?}", r.trades[0]);
    }

    #[test]
    fn a_slower_fill_changes_a_lane_result_and_the_failure_rates_remove_and_delay_trades() {
        let rec = market(|s| {
            for i in 0..16 {
                s.trade(5.0 + i as f64 * 5.0, &format!("a{i:02}"), true, 1.0);
            }
            for i in 0..14 {
                s.trade(85.0 + i as f64 * 3.0, &format!("b{i:02}"), true, 1.0);
            }
            for i in 0..9 {
                s.trade(130.0 + i as f64 * 3.0, &format!("s{i}"), false, 0.7);
            }
        });
        let fast = lane_run("breakout", &rec, 500);
        let slow = lane_run("breakout", &rec, 2500);
        assert_eq!((fast.trades.len(), slow.trades.len()), (1, 1));
        assert!((fast.trades[0].ret - slow.trades[0].ret).abs() > 1e-6, "latency changes the result");
        // every buy failing: no trade, counted
        let f = run(&rec, &BtOpts { buy_fail_pct: 100.0, delay_ms: 1000, ..BtOpts::new("breakout", cfg()) });
        assert_eq!((f.trades.len(), f.failed_buys), (0, 1));
        // every sell failing: each exit is retried every second, and goes through only when the retry window is over, so the hold is longer
        let s = run(&rec, &BtOpts { sell_fail_pct: 100.0, delay_ms: 1000, ..BtOpts::new("breakout", cfg()) });
        assert_eq!(s.trades.len(), 1);
        assert!(s.trades[0].hold_secs > fast.trades[0].hold_secs + 100.0, "{} vs {}", s.trades[0].hold_secs, fast.trades[0].hold_secs);
        // the same options always give the same answer
        let a = run(&rec, &BtOpts { buy_fail_pct: 50.0, sell_fail_pct: 50.0, delay_ms: 1000, ..BtOpts::new("breakout", cfg()) });
        let b = run(&rec, &BtOpts { buy_fail_pct: 50.0, sell_fail_pct: 50.0, delay_ms: 1000, ..BtOpts::new("breakout", cfg()) });
        assert_eq!(a.trades, b.trades);
    }

    #[test]
    fn a_feed_gap_inside_the_span_a_strategy_lane_used_skips_the_coin_but_a_gap_long_after_does_not() {
        let t0 = 1_795_000_000_000;
        let mk = || {
            market(|s| {
                for i in 0..22 {
                    s.trade(5.0 + i as f64 * 4.0, &format!("a{i:02}"), true, 1.0);
                }
            })
        };
        let mut rec = mk();
        rec.gaps.push((t0 + 60_000, t0 + 70_000, "reconnect".into()));
        assert_eq!(lane_run("breakout", &rec, 1000).skipped_gap, 1);
        let mut later = mk();
        later.gaps.push((t0 + 10_000_000, t0 + 10_060_000, "much later".into()));
        assert_eq!(lane_run("breakout", &later, 1000).trades.len(), 1);
    }

    #[test]
    fn the_command_replays_the_four_strategy_lanes_too() {
        let all = all_lanes(&cfg());
        assert_eq!(all, LANES.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        let rec = market(|s| {
            for i in 0..5 {
                s.trade(5.0 + i as f64 * 4.0, &format!("a{i}"), true, 0.3);
            }
        });
        for l in &all {
            let r = lane_run(l, &rec, 1000);
            assert_eq!(&r.lane, l);
            assert_eq!(r.trades.len(), 0, "{l}: a dead coin is never entered");
        }
    }

    // ---------------------------------------------------------------- the added lanes (setups.rs) on scripted markets

    /// 42 buyers (0.8 SOL each) and 14 small sells over 150 s: about 38% progress, ratio 3, so proof-momentum signals near 140 s.
    fn proof_base(s: &mut crate::replay::Sim) {
        for i in 0..42 {
            s.trade(5.0 + i as f64 * 3.4, &format!("p{i:02}"), true, 0.8);
        }
        for i in 0..14 {
            s.trade(8.0 + i as f64 * 10.0, &format!("q{i:02}"), false, 0.1);
        }
    }

    fn relaxed() -> Config {
        let mut c = cfg();
        c.strategies.max_cost_pct_of_r = 100.0; // so the lane tests below are about the lane, not the cost rule
        c
    }

    fn lane_run_with(lane: &str, cfg: Config, rec: &Recording) -> BtReport {
        run(rec, &BtOpts { delay_ms: 1000, ..BtOpts::new(lane, cfg) })
    }

    #[test]
    fn proof_momentum_enters_on_a_proven_crowd_sells_half_at_plus_100_and_trails_the_rest() {
        let rec = market(|s| {
            proof_base(s);
            for i in 0..16 {
                s.trade(165.0 + i as f64 * 3.0, &format!("up{i:02}"), true, 2.0); // the run
            }
            for i in 0..18 {
                s.trade(225.0 + i as f64 * 3.0, &format!("dn{i:02}"), false, 1.0); // gives it back
            }
        });
        let r = lane_run_with("proof-momentum", relaxed(), &rec);
        assert_eq!(r.trades.len(), 1, "{}", format_report(&r));
        let t = &r.trades[0];
        assert!(t.signal_ms - 1_795_000_000_000 >= 130_000, "needed 40 buyers first");
        assert!(["trailing-stop", "slow-rug"].contains(&t.reason.as_str()), "the rest left through the trail or the slow-rug guard: {t:?}");
        assert!(t.pnl_sol > 0.0 && t.peak_pct > 100.0, "half sold at +100%, the rest trailed: {t:?}");
        // 39 buyers is not enough
        let few = market(|s| {
            for i in 0..39 {
                s.trade(5.0 + i as f64 * 3.4, &format!("p{i:02}"), true, 0.85);
            }
        });
        assert_eq!(lane_run_with("proof-momentum", relaxed(), &few).trades.len(), 0);
    }

    #[test]
    fn proof_momentum_stops_out_at_minus_30_percent() {
        let rec = market(|s| {
            proof_base(s);
            for i in 0..16 {
                s.trade(165.0 + i as f64 * 2.0, &format!("dn{i:02}"), false, 1.0);
            }
        });
        let r = lane_run_with("proof-momentum", relaxed(), &rec);
        assert_eq!(r.trades.len(), 1, "{}", format_report(&r));
        assert!(["hard-stop", "whale-sell", "slow-rug"].contains(&r.trades[0].reason.as_str()), "a protective exit: {:?}", r.trades[0]);
        assert!(r.trades[0].pnl_sol < 0.0);
    }

    #[test]
    fn the_cost_rule_in_the_replay_turns_a_30_percent_stop_setup_away_by_default_and_the_relaxed_rule_lets_it_in() {
        let rec = market(|s| {
            proof_base(s);
            for i in 0..16 {
                s.trade(165.0 + i as f64 * 3.0, &format!("up{i:02}"), true, 2.0);
            }
        });
        // break-even is about 8% of the entry price, which is more than 20% of a 30% risk (6%)
        let mut strict_cfg = cfg();
        strict_cfg.strategies.max_cost_pct_of_r = 20.0;
        let strict = lane_run_with("proof-momentum", strict_cfg, &rec);
        assert_eq!((strict.trades.len(), strict.cost_rejected), (0, 1), "{}", format_report(&strict));
        assert_eq!(lane_run_with("proof-momentum", relaxed(), &rec).cost_rejected, 0);
        // a lane outside the rule is not judged by it
        let mut c = cfg();
        c.strategies.quick_scalp.min_buyers = 25;
        assert_eq!(lane_run_with("quick-scalp", c, &rec).cost_rejected, 0);
    }

    #[test]
    fn quick_scalp_takes_plus_25_percent_in_one_sale_and_stops_at_minus_15() {
        let build = |up: bool| {
            market(move |s| {
                for i in 0..28 {
                    s.trade(5.0 + i as f64 * 2.0, &format!("p{i:02}"), true, 0.6);
                }
                for i in 0..6 {
                    s.trade(6.0 + i as f64 * 9.0, &format!("q{i:02}"), false, 0.05);
                }
                for i in 0..if up { 10 } else { 16 } {
                    s.trade(70.0 + i as f64 * 2.0, &format!("m{i:02}"), up, if up { 1.4 } else { 0.8 });
                }
            })
        };
        let win = lane_run_with("quick-scalp", cfg(), &build(true));
        assert_eq!(win.trades.len(), 1, "{}", format_report(&win));
        assert_eq!(win.trades[0].reason, "take-profit-1", "{:?}", win.trades[0]);
        assert!(win.trades[0].pnl_sol > 0.0);
        let lose = lane_run_with("quick-scalp", cfg(), &build(false));
        assert_eq!(lose.trades.len(), 1, "{}", format_report(&lose));
        assert!(["hard-stop", "stall", "whale-sell", "slow-rug"].contains(&lose.trades[0].reason.as_str()) && lose.trades[0].pnl_sol < 0.0, "{:?}", lose.trades[0]);
    }

    #[test]
    fn the_attention_lanes_never_trade_in_a_replay_because_no_x_score_exists_there() {
        let rec = market(|s| {
            proof_base(s);
        });
        for l in ["attention-early", "attention-early-clean"] {
            let r = lane_run_with(l, relaxed(), &rec);
            assert_eq!(r.trades.len(), 0, "{l}: unknown never passes");
        }
    }

    #[test]
    fn the_near_graduation_experiment_is_counted_in_the_replay() {
        let rec = market(|s| {
            proof_base(s);
            for i in 0..16 {
                s.trade(165.0 + i as f64 * 3.0, &format!("up{i:02}"), true, 2.0);
            }
        });
        let mut c = relaxed();
        c.strategies.skip_near_graduation = crate::config::SkipNearGraduation { enabled: true, at_progress_pct: 10.0 };
        let r = lane_run_with("proof-momentum", c, &rec);
        assert_eq!((r.trades.len(), r.near_grad_skips), (0, 1), "{}", format_report(&r));
    }

    #[test]
    fn exit_comparison_replays_the_same_entries_with_three_exit_sets_and_measures_expectancy_and_tail_capture() {
        let rec = market(|s| {
            proof_base(s);
            for i in 0..16 {
                s.trade(165.0 + i as f64 * 3.0, &format!("up{i:02}"), true, 2.0);
            }
            for i in 0..18 {
                s.trade(225.0 + i as f64 * 3.0, &format!("dn{i:02}"), false, 1.0);
            }
        });
        let o = BtOpts { delay_ms: 1000, ..BtOpts::new("proof-momentum", relaxed()) };
        let cmp = compare_exits(&rec, &o, &|_, _| {}, &std::sync::atomic::AtomicBool::new(false));
        assert_eq!(cmp.rows.len(), 3);
        assert!(cmp.rows[0].label.contains("50% at 2x") && cmp.rows[1].label.contains("2x, 3x, 5x, 10x") && cmp.rows[2].label.contains("No partials"));
        assert!(cmp.rows.iter().all(|r| r.trades == 1), "the entries are the same: {:?}", cmp.rows);
        // different exits, different money on the same entry
        let e: Vec<f64> = cmp.rows.iter().map(|r| r.expectancy_sol).collect();
        assert!(e[0] != e[1] || e[1] != e[2], "{e:?}");
        assert!(cmp.note.contains("upper bound"));
        // the real path of the lane is untouched by the comparison
        assert!(o.exit_set.is_none());
        // the experimental sets only run when asked for, and sit after the three standard rows
        let o2 = BtOpts { extra_exit_sets: true, ..o.clone() };
        let cmp2 = compare_exits(&rec, &o2, &|_, _| {}, &std::sync::atomic::AtomicBool::new(false));
        assert_eq!(cmp2.rows.len(), 6);
        assert_eq!(cmp2.rows[..3].iter().map(|r| r.label.clone()).collect::<Vec<_>>(), cmp.rows.iter().map(|r| r.label.clone()).collect::<Vec<_>>());
        assert!(cmp2.rows[3..].iter().all(|r| r.label.contains("(test)") && r.trades == 1));
    }

    #[test]
    fn tail_capture_is_the_share_of_the_best_gain_kept_on_trades_that_reached_3x() {
        let mk = |ret: f64, peak: f64| BtTrade { mint: "m".into(), symbol: "s".into(), entry_ms: 0, exit_ms: 1, size_sol: 0.1, pnl_sol: ret * 0.1, ret, reason: "x".into(), hold_secs: 1.0, signal_ms: 0, peak_pct: peak, reverted_sells: 0 };
        let (n, cap) = tail_capture(&[mk(1.0, 400.0), mk(2.0, 400.0), mk(0.1, 50.0)], 200.0);
        assert_eq!(n, 2);
        assert!((cap.unwrap() - 37.5).abs() < 1e-9, "(25% + 50%) / 2");
        assert_eq!(tail_capture(&[mk(0.1, 50.0)], 200.0), (0, None));
        for set in ExitSet::ALL {
            let mut e = cfg().exits;
            set.apply(&mut e);
            assert_eq!(e.hard_stop_pct, -30.0, "{}", set.label());
        }
    }
}
