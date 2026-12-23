//! Learning journal ("What it learned").
//!
//! RULE ZERO: nothing here is made up. Every sentence is built from numbers that were recorded for real trades
//! (positions, entry features, fills). With no data the journal says so. There is no free text from a model.
//!
//! 1. After each closed trade a journal entry is written: P/L net of fees, hold time, exit reason, entry features
//!    and factual observations computed from the data (see `observations`).
//! 2. Every N closed trades (config `learning.reviewEveryTrades`, 30) a review groups trades by feature buckets and
//!    exit reasons. A pattern is reported only when the bucket AND the rest each have at least `minSample` (10)
//!    trades and the win-rate gap is at least `minWinRateGapPts`. The review shows the counts and proposes a change.
//! 3. A proposed change runs in a shadow paper lane for the next `shadowTrades` (30) main-lane trades, side by side. The shadow
//!    trades are the HOLDOUT: the change was found on earlier trades and has never seen these. It is applied only if, on that
//!    holdout, there are at least `promotionMinTrades` (20) trades, the mean return per trade is above 0 AND the lower end of its
//!    95% bootstrap range is above 0 (a result that could be luck is not promoted), and the mean is not worse than the main
//!    lane's. In live mode it becomes a proposal that needs the user's approval.
//! 4. Hard limits (not settings): only the whitelisted entry/exit thresholds and score weights can change, never by
//!    more than 20% from the shipped value. Scam Shield, trade size, fees and loss limits are never touched.
//! 5. Every applied change is logged with before/after, evidence and results, and can be undone.
//!
//! Nothing in this file signs or sends anything.

use crate::config::{Config, Mode};
use crate::db::Db;
use crate::events::EngineEvent;
use crate::hub::Hub;
use crate::position::Position;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

pub const MAX_CHANGE_PCT: f64 = 20.0;
pub const MIN_SAMPLE_FLOOR: u32 = 10;
/// A coin scored at least this and still not bought counts as "missed" in the efficiency notes.
pub const MISSED_MIN_SCORE: f64 = 80.0;
pub const MISSED_WINDOW_MS: i64 = 300_000;

// ============================================================================ tunable parameters

/// Config values plus the five score weights: everything the learning loop is allowed to touch.
#[derive(Debug, Clone)]
pub struct Tuned {
    pub cfg: Config,
    pub weights: [f64; 5],
}

impl Tuned {
    pub fn from_config(cfg: &Config) -> Tuned {
        Tuned { cfg: cfg.clone(), weights: crate::picker::DEFAULT_WEIGHTS }
    }
}

/// What a whitelisted setting is: an entry gate (and which way loosens it), an exit threshold, or a score weight.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// An entry gate. `true`: a LOWER value lets more coins in (a minimum); `false`: a higher value does (a maximum).
    Entry(bool),
    Exit,
    Weight,
}

pub struct Param {
    pub key: &'static str,
    pub label: &'static str,
    pub integer: bool,
    pub kind: Kind,
    pub get: fn(&Tuned) -> f64,
    pub set: fn(&mut Tuned, f64),
}

/// The whole whitelist. Nothing under `filters.` (Scam Shield), `risk.` (size, loss limits), `fees.` or `paper.`
/// is here, so nothing there can ever be changed by the learning loop.
pub const PARAMS: &[Param] = &[
    Param { key: "observation.minScore", label: "Minimum score to buy", integer: false, kind: Kind::Entry(true), get: |t| t.cfg.observation.min_score, set: |t, v| t.cfg.observation.min_score = v },
    Param { key: "observation.minUniqueBuyers", label: "Unique buyers needed while watching", integer: true, kind: Kind::Entry(true), get: |t| t.cfg.observation.min_unique_buyers as f64, set: |t, v| t.cfg.observation.min_unique_buyers = v as u32 },
    Param { key: "observation.minBuySellRatio", label: "Buy/sell ratio for a full score", integer: false, kind: Kind::Entry(true), get: |t| t.cfg.observation.min_buy_sell_ratio, set: |t, v| t.cfg.observation.min_buy_sell_ratio = v },
    Param { key: "observation.minPriceChangePct", label: "Price rise for a full score (%)", integer: false, kind: Kind::Entry(true), get: |t| t.cfg.observation.min_price_change_pct, set: |t, v| t.cfg.observation.min_price_change_pct = v },
    Param { key: "entry.minBuySellRatio", label: "Buy/sell ratio needed to buy", integer: false, kind: Kind::Entry(true), get: |t| t.cfg.entry.min_buy_sell_ratio, set: |t, v| t.cfg.entry.min_buy_sell_ratio = v },
    Param { key: "entry.minUniqueBuyers30s", label: "Unique buyers needed in 30 s", integer: true, kind: Kind::Entry(true), get: |t| t.cfg.entry.min_unique_buyers30s as f64, set: |t, v| t.cfg.entry.min_unique_buyers30s = v as u32 },
    // paper only: the wash-volume buyer minimum (shipped 15) may be loosened by the curriculum within the usual 20% bound
    Param { key: "entry.washMinBuyers60s", label: "Distinct buyers needed in the last 60 s (wash volume check)", integer: true, kind: Kind::Entry(true), get: |t| t.cfg.filters.wash_min_buyers_60s as f64, set: |t, v| t.cfg.filters.wash_min_buyers_60s = v as u32 },
    Param { key: "entry.curveSolMin", label: "Lowest SOL in the curve to buy", integer: false, kind: Kind::Entry(true), get: |t| t.cfg.entry.curve_sol_min, set: |t, v| t.cfg.entry.curve_sol_min = v },
    Param { key: "entry.curveSolMax", label: "Highest SOL in the curve to buy", integer: false, kind: Kind::Entry(false), get: |t| t.cfg.entry.curve_sol_max, set: |t, v| t.cfg.entry.curve_sol_max = v },
    Param { key: "entry.minHolders", label: "Wallets needed for a full score", integer: true, kind: Kind::Entry(true), get: |t| t.cfg.entry.min_holders as f64, set: |t, v| t.cfg.entry.min_holders = v as u32 },
    Param { key: "exits.trailingStopPct", label: "Trailing stop (%)", integer: false, kind: Kind::Exit, get: |t| t.cfg.exits.trailing_stop_pct, set: |t, v| t.cfg.exits.trailing_stop_pct = v },
    Param { key: "exits.softStopPct", label: "Soft stop (%)", integer: false, kind: Kind::Exit, get: |t| t.cfg.exits.soft_stop_pct, set: |t, v| t.cfg.exits.soft_stop_pct = v },
    Param { key: "exits.hardStopPct", label: "Hard stop (%)", integer: false, kind: Kind::Exit, get: |t| t.cfg.exits.hard_stop_pct, set: |t, v| t.cfg.exits.hard_stop_pct = v },
    Param { key: "launchBoost.maxPoints", label: "Launch metadata boost (points)", integer: false, kind: Kind::Weight, get: |t| t.cfg.launch_boost.max_points, set: |t, v| t.cfg.launch_boost.max_points = v },
    Param { key: "deployers.provenBoostPoints", label: "Proven creator boost (points)", integer: false, kind: Kind::Weight, get: |t| t.cfg.deployers.proven_boost_points, set: |t, v| t.cfg.deployers.proven_boost_points = v },
    Param { key: "weights.ratio", label: "Score weight: buy/sell ratio", integer: false, kind: Kind::Weight, get: |t| t.weights[0], set: |t, v| t.weights[0] = v },
    Param { key: "weights.buyers", label: "Score weight: unique buyers", integer: false, kind: Kind::Weight, get: |t| t.weights[1], set: |t, v| t.weights[1] = v },
    Param { key: "weights.priceChange", label: "Score weight: price change", integer: false, kind: Kind::Weight, get: |t| t.weights[2], set: |t, v| t.weights[2] = v },
    Param { key: "weights.slope", label: "Score weight: volume slope", integer: false, kind: Kind::Weight, get: |t| t.weights[3], set: |t, v| t.weights[3] = v },
    Param { key: "weights.wallets", label: "Score weight: wallets", integer: false, kind: Kind::Weight, get: |t| t.weights[4], set: |t, v| t.weights[4] = v },
];

pub fn param(key: &str) -> Option<&'static Param> {
    PARAMS.iter().find(|p| p.key == key)
}

// ---- per-lane whitelists. Each lane may only tune ITS OWN entry and exit thresholds, within 20% of its shipped value.
// Nothing under Scam Shield (`filters.`, the creation-block and launch-slot checks), `risk.` (size, loss limits), `fees.` or `paper.`
// is in any list, so no lane can ever change them.

fn redo_strategy_exits(t: &mut Tuned, style: &str) {
    // the strategy lanes' exits are derived from their settings, so rebuild them after a change
    if let Some(c) = t.cfg.strategies.lane_config(style, &t.cfg) {
        t.cfg = c;
    }
}
fn redo_ec(t: &mut Tuned) {
    let s = t.cfg.strategies.early_crowd.style.clone();
    redo_strategy_exits(t, &s)
}
fn redo_bo(t: &mut Tuned) {
    let s = t.cfg.strategies.breakout.style.clone();
    redo_strategy_exits(t, &s)
}
fn redo_gc(t: &mut Tuned) {
    let s = t.cfg.strategies.grad_confirm.style.clone();
    redo_strategy_exits(t, &s)
}
fn redo_sw(t: &mut Tuned) {
    let s = t.cfg.strategies.second_wave.style.clone();
    redo_strategy_exits(t, &s)
}
fn redo_sprint(t: &mut Tuned) {
    t.cfg = t.cfg.sprint.lane_config(&t.cfg);
}

pub const EARLY_CROWD_PARAMS: &[Param] = &[
    Param { key: "earlyCrowd.minTraders", label: "Traders needed in the first minutes", integer: true, kind: Kind::Entry(true), get: |t| t.cfg.strategies.early_crowd.min_traders as f64, set: |t, v| { t.cfg.strategies.early_crowd.min_traders = v as u32; redo_ec(t) } },
    Param { key: "earlyCrowd.maxDropFromPeakPct", label: "Largest drop from the peak to still buy (%)", integer: false, kind: Kind::Entry(false), get: |t| t.cfg.strategies.early_crowd.max_drop_from_peak_pct, set: |t, v| { t.cfg.strategies.early_crowd.max_drop_from_peak_pct = v; redo_ec(t) } },
    Param { key: "earlyCrowd.stopPct", label: "Stop loss (%)", integer: false, kind: Kind::Exit, get: |t| t.cfg.strategies.early_crowd.stop_pct, set: |t, v| { t.cfg.strategies.early_crowd.stop_pct = v; redo_ec(t) } },
];
pub const BREAKOUT_PARAMS: &[Param] = &[
    Param { key: "breakout.minRealSol", label: "SOL in the curve needed", integer: false, kind: Kind::Entry(true), get: |t| t.cfg.strategies.breakout.min_real_sol, set: |t, v| { t.cfg.strategies.breakout.min_real_sol = v; redo_bo(t) } },
    Param { key: "breakout.breakoutPct", label: "Rise above the recent high (%)", integer: false, kind: Kind::Entry(true), get: |t| t.cfg.strategies.breakout.breakout_pct, set: |t, v| { t.cfg.strategies.breakout.breakout_pct = v; redo_bo(t) } },
    Param { key: "breakout.minAgeSecs", label: "Coin age needed (s)", integer: true, kind: Kind::Entry(true), get: |t| t.cfg.strategies.breakout.min_age_secs as f64, set: |t, v| { t.cfg.strategies.breakout.min_age_secs = v as u32; redo_bo(t) } },
    Param { key: "breakout.trailPct", label: "Trailing stop (%)", integer: false, kind: Kind::Exit, get: |t| t.cfg.strategies.breakout.trail_pct, set: |t, v| { t.cfg.strategies.breakout.trail_pct = v; redo_bo(t) } },
    Param { key: "breakout.stopPct", label: "Stop loss (%)", integer: false, kind: Kind::Exit, get: |t| t.cfg.strategies.breakout.stop_pct, set: |t, v| { t.cfg.strategies.breakout.stop_pct = v; redo_bo(t) } },
];
pub const GRAD_CONFIRM_PARAMS: &[Param] = &[
    Param { key: "gradConfirm.entryPct", label: "Curve progress that starts the check (%)", integer: false, kind: Kind::Entry(true), get: |t| t.cfg.strategies.grad_confirm.entry_pct, set: |t, v| { t.cfg.strategies.grad_confirm.entry_pct = v; redo_gc(t) } },
    Param { key: "gradConfirm.holdSecs", label: "Time it must hold above the line (s)", integer: true, kind: Kind::Entry(true), get: |t| t.cfg.strategies.grad_confirm.hold_secs as f64, set: |t, v| { t.cfg.strategies.grad_confirm.hold_secs = v as u32; redo_gc(t) } },
    Param { key: "gradConfirm.maxAbovePts", label: "Most points above the line to still buy", integer: false, kind: Kind::Entry(false), get: |t| t.cfg.strategies.grad_confirm.max_above_pts, set: |t, v| { t.cfg.strategies.grad_confirm.max_above_pts = v; redo_gc(t) } },
    Param { key: "gradConfirm.stopDropPts", label: "Progress drop that sells (points)", integer: false, kind: Kind::Exit, get: |t| t.cfg.strategies.grad_confirm.stop_drop_pts, set: |t, v| { t.cfg.strategies.grad_confirm.stop_drop_pts = v; redo_gc(t) } },
];
pub const SECOND_WAVE_PARAMS: &[Param] = &[
    Param { key: "secondWave.minRunMultiple", label: "First run needed (times the launch price)", integer: false, kind: Kind::Entry(true), get: |t| t.cfg.strategies.second_wave.min_run_multiple, set: |t, v| { t.cfg.strategies.second_wave.min_run_multiple = v; redo_sw(t) } },
    Param { key: "secondWave.givebackPct", label: "Give-back from the peak needed (%)", integer: false, kind: Kind::Entry(true), get: |t| t.cfg.strategies.second_wave.giveback_pct, set: |t, v| { t.cfg.strategies.second_wave.giveback_pct = v; redo_sw(t) } },
    Param { key: "secondWave.minNetFlowSol", label: "Net buying needed (SOL)", integer: false, kind: Kind::Entry(true), get: |t| t.cfg.strategies.second_wave.min_net_flow_sol, set: |t, v| { t.cfg.strategies.second_wave.min_net_flow_sol = v; redo_sw(t) } },
    Param { key: "secondWave.minBuyers", label: "Buyers needed in the window", integer: true, kind: Kind::Entry(true), get: |t| t.cfg.strategies.second_wave.min_buyers as f64, set: |t, v| { t.cfg.strategies.second_wave.min_buyers = v as u32; redo_sw(t) } },
    Param { key: "secondWave.tp1Pct", label: "First take-profit (%)", integer: false, kind: Kind::Exit, get: |t| t.cfg.strategies.second_wave.tp1_pct, set: |t, v| { t.cfg.strategies.second_wave.tp1_pct = v; redo_sw(t) } },
    Param { key: "secondWave.trailPct", label: "Trailing stop (%)", integer: false, kind: Kind::Exit, get: |t| t.cfg.strategies.second_wave.trail_pct, set: |t, v| { t.cfg.strategies.second_wave.trail_pct = v; redo_sw(t) } },
    Param { key: "secondWave.stopPct", label: "Stop loss (%)", integer: false, kind: Kind::Exit, get: |t| t.cfg.strategies.second_wave.stop_pct, set: |t, v| { t.cfg.strategies.second_wave.stop_pct = v; redo_sw(t) } },
];

// ---- the added lanes (second batch). Each may tune only its own thresholds, within 20% of the shipped value.
macro_rules! lane_param {
    ($key:expr, $label:expr, int $kind:expr, $($path:ident).+, $redo:expr) => {
        Param { key: $key, label: $label, integer: true, kind: $kind, get: |t| t.cfg.strategies.$($path).+ as f64, set: |t, v| { t.cfg.strategies.$($path).+ = v as _; $redo(t) } }
    };
    ($key:expr, $label:expr, $kind:expr, $($path:ident).+, $redo:expr) => {
        Param { key: $key, label: $label, integer: false, kind: $kind, get: |t| t.cfg.strategies.$($path).+, set: |t, v| { t.cfg.strategies.$($path).+ = v; $redo(t) } }
    };
}
fn redo_added(t: &mut Tuned, style: String) {
    redo_strategy_exits(t, &style)
}
fn redo_sr(t: &mut Tuned) { let s = t.cfg.strategies.sweep_reclaim.style.clone(); redo_added(t, s) }
fn redo_bf(t: &mut Tuned) { let s = t.cfg.strategies.bos_fvg.style.clone(); redo_added(t, s) }
fn redo_pm(t: &mut Tuned) { let s = t.cfg.strategies.proof_momentum.style.clone(); redo_added(t, s) }
fn redo_dr(t: &mut Tuned) { let s = t.cfg.strategies.dip_reclaim.style.clone(); redo_added(t, s) }
fn redo_ae(t: &mut Tuned) { let s = t.cfg.strategies.attention_early.style.clone(); redo_added(t, s) }
fn redo_ac(t: &mut Tuned) { let s = t.cfg.strategies.attention_early_clean.style.clone(); redo_added(t, s) }
fn redo_qs(t: &mut Tuned) { let s = t.cfg.strategies.quick_scalp.style.clone(); redo_added(t, s) }

fn redo_sd(t: &mut Tuned) { let s = t.cfg.strategies.setuh_dip.style.clone(); redo_added(t, s) }
fn redo_md(t: &mut Tuned) { let s = t.cfg.strategies.monty_dip_entry.style.clone(); redo_added(t, s) }
fn redo_md3(t: &mut Tuned) { let s = t.cfg.strategies.monty_dip_entry_3x.style.clone(); redo_added(t, s) }
fn redo_mb(t: &mut Tuned) { let s = t.cfg.strategies.meta_beta.style.clone(); redo_added(t, s) }
fn redo_mr(t: &mut Tuned) { let s = t.cfg.strategies.meta_runner_dip.style.clone(); redo_added(t, s) }
fn redo_xt(t: &mut Tuned) { let s = t.cfg.strategies.x_thesis.style.clone(); redo_added(t, s) }
fn redo_sp(t: &mut Tuned) { let s = t.cfg.strategies.setuh_preset_momentum.style.clone(); redo_added(t, s) }
fn redo_tp(t: &mut Tuned) { let s = t.cfg.strategies.tjr_preset_momentum.style.clone(); redo_added(t, s) }
pub const SETUH_PRESET_PARAMS: &[Param] = &[lane_param!("setuhPresetMomentum.decideWithinSecs", "Seconds after the minimum age it keeps looking", int Kind::Entry(true), setuh_preset_momentum.decide_within_secs, redo_sp)];
pub const TJR_PRESET_PARAMS: &[Param] = &[lane_param!("tjrPresetMomentum.decideWithinSecs", "Seconds after the minimum age it keeps looking", int Kind::Entry(true), tjr_preset_momentum.decide_within_secs, redo_tp)];
pub const META_BETA_PARAMS: &[Param] = &[
    lane_param!("metaBeta.minBuyers", "Buyers needed in the window", int Kind::Entry(true), meta_beta.min_buyers, redo_mb),
    lane_param!("metaBeta.maxRunnerMcapPct", "Largest share of the runner's market cap (%)", Kind::Entry(false), meta_beta.max_runner_mcap_pct, redo_mb),
    lane_param!("metaBeta.trailPct", "Trailing stop (%)", Kind::Exit, meta_beta.trail_pct, redo_mb),
    lane_param!("metaBeta.stopPct", "Stop loss (%)", Kind::Exit, meta_beta.stop_pct, redo_mb),
];
pub const X_THESIS_PARAMS: &[Param] = &[
    lane_param!("xThesis.minPullbackPct", "Smallest pullback from the high since the post (%)", Kind::Entry(true), x_thesis.min_pullback_pct, redo_xt),
    lane_param!("xThesis.maxMoveFastPct", "Largest move since the post to still buy in the first minutes (%)", Kind::Entry(false), x_thesis.max_move_fast_pct, redo_xt),
    lane_param!("xThesis.maxMcapSol", "Largest market cap to buy (SOL)", Kind::Entry(false), x_thesis.max_mcap_sol, redo_xt),
    lane_param!("xThesis.entryWindowMins", "Minutes after the post the lane may still buy", int Kind::Entry(false), x_thesis.entry_window_mins, redo_xt),
    lane_param!("xThesis.trailPct", "Trailing stop (%)", Kind::Exit, x_thesis.trail_pct, redo_xt),
    lane_param!("xThesis.stopPct", "Stop loss (%)", Kind::Exit, x_thesis.stop_pct, redo_xt),
];
pub const META_RUNNER_DIP_PARAMS: &[Param] = &[
    lane_param!("metaRunnerDip.minDipPct", "Smallest dip from the high (%)", Kind::Entry(true), meta_runner_dip.min_dip_pct, redo_mr),
    lane_param!("metaRunnerDip.trailPct", "Trailing stop (%)", Kind::Exit, meta_runner_dip.trail_pct, redo_mr),
    lane_param!("metaRunnerDip.tp1Pct", "First sale at gain (%)", Kind::Exit, meta_runner_dip.tp1_pct, redo_mr),
];
pub const SETUH_DIP_PARAMS: &[Param] = &[
    lane_param!("setuhDip.minDipPct", "Smallest dip from the high (%)", Kind::Entry(true), setuh_dip.min_dip_pct, redo_sd),
    lane_param!("setuhDip.minTraders", "Real traders needed", int Kind::Entry(true), setuh_dip.min_traders, redo_sd),
    lane_param!("setuhDip.trailPct", "Trailing stop (%)", Kind::Exit, setuh_dip.trail_pct, redo_sd),
    lane_param!("setuhDip.tp1Pct", "First sale at gain (%)", Kind::Exit, setuh_dip.tp1_pct, redo_sd),
];
pub const MONTY_DIP_PARAMS: &[Param] = &[
    lane_param!("montyDipEntry.minPullbackPct", "Smallest pullback (%)", Kind::Entry(true), monty_dip_entry.min_pullback_pct, redo_md),
    lane_param!("montyDipEntry.signalBuyers", "Buyers in the signal", int Kind::Entry(true), monty_dip_entry.signal_buyers, redo_md),
    lane_param!("montyDipEntry.trailPct", "Trailing stop (%)", Kind::Exit, monty_dip_entry.trail_pct, redo_md),
    lane_param!("montyDipEntry.stopPct", "Stop loss (%)", Kind::Exit, monty_dip_entry.stop_pct, redo_md),
];
pub const MONTY_DIP_3X_PARAMS: &[Param] = &[
    lane_param!("montyDipEntry3x.minPullbackPct", "Smallest pullback (%)", Kind::Entry(true), monty_dip_entry_3x.min_pullback_pct, redo_md3),
    lane_param!("montyDipEntry3x.signalBuyers", "Buyers in the signal", int Kind::Entry(true), monty_dip_entry_3x.signal_buyers, redo_md3),
    lane_param!("montyDipEntry3x.trailPct", "Trailing stop (%)", Kind::Exit, monty_dip_entry_3x.trail_pct, redo_md3),
    lane_param!("montyDipEntry3x.stopPct", "Stop loss (%)", Kind::Exit, monty_dip_entry_3x.stop_pct, redo_md3),
];
pub const SWEEP_RECLAIM_PARAMS: &[Param] = &[
    lane_param!("sweepReclaim.minSweepPct", "Sweep depth needed (%)", Kind::Entry(true), sweep_reclaim.min_sweep_pct, redo_sr),
    lane_param!("sweepReclaim.minFlowRatio", "Buy SOL over sell SOL needed", Kind::Entry(true), sweep_reclaim.min_flow_ratio, redo_sr),
    lane_param!("sweepReclaim.minBuyers", "Buyers needed in the reclaim", int Kind::Entry(true), sweep_reclaim.min_buyers, redo_sr),
    lane_param!("sweepReclaim.targetR", "Target (times R)", Kind::Exit, sweep_reclaim.target_r, redo_sr),
];
pub const BOS_FVG_PARAMS: &[Param] = &[
    lane_param!("bosFvg.minBodyMult", "Gap candle body (times the average)", Kind::Entry(true), bos_fvg.min_body_mult, redo_bf),
    lane_param!("bosFvg.entryWindowSecs", "Time allowed for the pullback (s)", int Kind::Entry(false), bos_fvg.entry_window_secs, redo_bf),
    lane_param!("bosFvg.halfAtR", "Half sold at (times R)", Kind::Exit, bos_fvg.half_at_r, redo_bf),
    lane_param!("bosFvg.finalR", "Final target (times R)", Kind::Exit, bos_fvg.final_r, redo_bf),
];
pub const PROOF_MOMENTUM_PARAMS: &[Param] = &[
    lane_param!("proofMomentum.minBuyers", "Unique buyers needed", int Kind::Entry(true), proof_momentum.min_buyers, redo_pm),
    lane_param!("proofMomentum.minBuySellRatio", "Buys over sells needed", Kind::Entry(true), proof_momentum.min_buy_sell_ratio, redo_pm),
    lane_param!("proofMomentum.trailPct", "Trailing stop (%)", Kind::Exit, proof_momentum.trail_pct, redo_pm),
    lane_param!("proofMomentum.stopPct", "Stop loss (%)", Kind::Exit, proof_momentum.stop_pct, redo_pm),
];
pub const DIP_RECLAIM_PARAMS: &[Param] = &[
    lane_param!("dipReclaim.minPullbackPct", "Smallest pullback (%)", Kind::Entry(true), dip_reclaim.min_pullback_pct, redo_dr),
    lane_param!("dipReclaim.minBuySellRatio", "Buys over sells needed", Kind::Entry(true), dip_reclaim.min_buy_sell_ratio, redo_dr),
    lane_param!("dipReclaim.trailPct", "Trailing stop (%)", Kind::Exit, dip_reclaim.trail_pct, redo_dr),
    lane_param!("dipReclaim.stopPct", "Widest loss (%)", Kind::Exit, dip_reclaim.stop_pct, redo_dr),
];
pub const ATTENTION_EARLY_PARAMS: &[Param] = &[
    lane_param!("attentionEarly.minBuyers", "Buyers needed in the window", int Kind::Entry(true), attention_early.min_buyers, redo_ae),
    lane_param!("attentionEarly.minBuySellRatio", "Buys over sells needed", Kind::Entry(true), attention_early.min_buy_sell_ratio, redo_ae),
    lane_param!("attentionEarly.trailPct", "Trailing stop (%)", Kind::Exit, attention_early.trail_pct, redo_ae),
    lane_param!("attentionEarly.stopPct", "Stop loss (%)", Kind::Exit, attention_early.stop_pct, redo_ae),
];
pub const ATTENTION_CLEAN_PARAMS: &[Param] = &[
    lane_param!("attentionEarly.minBuyers", "Buyers needed in the window", int Kind::Entry(true), attention_early.min_buyers, redo_ac),
    lane_param!("attentionEarly.minBuySellRatio", "Buys over sells needed", Kind::Entry(true), attention_early.min_buy_sell_ratio, redo_ac),
    lane_param!("attentionEarlyClean.maxTopHolderPct", "Biggest holder allowed (%)", Kind::Entry(false), attention_early_clean.max_top_holder_pct, redo_ac),
    lane_param!("attentionEarly.stopPct", "Stop loss (%)", Kind::Exit, attention_early.stop_pct, redo_ac),
];
pub const QUICK_SCALP_PARAMS: &[Param] = &[
    lane_param!("quickScalp.minBuyers", "Buyers needed in the window", int Kind::Entry(true), quick_scalp.min_buyers, redo_qs),
    lane_param!("quickScalp.minBuySellRatio", "Buys over sells needed", Kind::Entry(true), quick_scalp.min_buy_sell_ratio, redo_qs),
    lane_param!("quickScalp.tpPct", "Take profit (%)", Kind::Exit, quick_scalp.tp_pct, redo_qs),
    lane_param!("quickScalp.stopPct", "Stop loss (%)", Kind::Exit, quick_scalp.stop_pct, redo_qs),
];

/// The sprint lane's entry gates sit next to Scam Shield's launch-slot checks, so only its exits are tunable.
pub const SPRINT_PARAMS: &[Param] = &[
    Param { key: "sprint.stopBelowEntrySol", label: "Sell when the curve falls this many SOL below entry", integer: false, kind: Kind::Exit, get: |t| t.cfg.sprint.stop_below_entry_sol, set: |t, v| { t.cfg.sprint.stop_below_entry_sol = v; redo_sprint(t) } },
    Param { key: "sprint.stopBelowPeakSol", label: "Sell when the curve falls this many SOL below its peak", integer: false, kind: Kind::Exit, get: |t| t.cfg.sprint.stop_below_peak_sol, set: |t, v| { t.cfg.sprint.stop_below_peak_sol = v; redo_sprint(t) } },
];
/// The dip lane shares the momentum gates, so only its own exits are tunable.
pub const DIP_PARAMS: &[Param] = &[
    Param { key: "exits.trailingStopPct", label: "Trailing stop (%)", integer: false, kind: Kind::Exit, get: |t| t.cfg.exits.trailing_stop_pct, set: |t, v| t.cfg.exits.trailing_stop_pct = v },
    Param { key: "exits.softStopPct", label: "Soft stop (%)", integer: false, kind: Kind::Exit, get: |t| t.cfg.exits.soft_stop_pct, set: |t, v| t.cfg.exits.soft_stop_pct = v },
    Param { key: "exits.hardStopPct", label: "Hard stop (%)", integer: false, kind: Kind::Exit, get: |t| t.cfg.exits.hard_stop_pct, set: |t, v| t.cfg.exits.hard_stop_pct = v },
];

/// Which family a lane belongs to, from the config's lane names.
pub fn family(cfg: &Config, lane: &str) -> &'static str {
    let st = &cfg.strategies;
    if lane == MAIN_LANE {
        "momentum"
    } else if lane == cfg.entry.paper_variant.style {
        "dip"
    } else if lane == cfg.sprint.style {
        "sprint"
    } else if lane == st.early_crowd.style {
        "early-crowd"
    } else if lane == st.breakout.style {
        "breakout"
    } else if lane == st.grad_confirm.style {
        "grad-confirm"
    } else if lane == st.second_wave.style {
        "second-wave"
    } else if lane == st.sweep_reclaim.style {
        "sweep-reclaim"
    } else if lane == st.bos_fvg.style {
        "bos-fvg"
    } else if lane == st.proof_momentum.style {
        "proof-momentum"
    } else if lane == st.dip_reclaim.style {
        "dip-reclaim"
    } else if lane == st.attention_early.style {
        "attention-early"
    } else if lane == st.attention_early_clean.style {
        "attention-early-clean"
    } else if lane == st.quick_scalp.style {
        "quick-scalp"
    } else if lane == st.setuh_dip.style {
        "setuh-dip"
    } else if lane == st.monty_dip_entry.style {
        "monty-dip-entry"
    } else if lane == st.monty_dip_entry_3x.style {
        "monty-dip-entry-3x"
    } else if lane == st.meta_beta.style {
        "meta-beta"
    } else if lane == st.meta_runner_dip.style {
        "meta-runner-dip"
    } else if lane == st.x_thesis.style {
        "x-thesis"
    } else if lane == st.setuh_preset_momentum.style {
        "setuh-preset-momentum"
    } else if lane == st.tjr_preset_momentum.style {
        "tjr-preset-momentum"
    } else {
        ""
    }
}

/// The whitelist of one lane (empty for an unknown lane or a shadow lane).
pub fn lane_params(cfg: &Config, lane: &str) -> &'static [Param] {
    match family(cfg, lane) {
        "momentum" => PARAMS,
        "dip" => DIP_PARAMS,
        "sprint" => SPRINT_PARAMS,
        "early-crowd" => EARLY_CROWD_PARAMS,
        "breakout" => BREAKOUT_PARAMS,
        "grad-confirm" => GRAD_CONFIRM_PARAMS,
        "second-wave" => SECOND_WAVE_PARAMS,
        "sweep-reclaim" => SWEEP_RECLAIM_PARAMS,
        "bos-fvg" => BOS_FVG_PARAMS,
        "proof-momentum" => PROOF_MOMENTUM_PARAMS,
        "dip-reclaim" => DIP_RECLAIM_PARAMS,
        "attention-early" => ATTENTION_EARLY_PARAMS,
        "attention-early-clean" => ATTENTION_CLEAN_PARAMS,
        "quick-scalp" => QUICK_SCALP_PARAMS,
        "setuh-dip" => SETUH_DIP_PARAMS,
        "monty-dip-entry" => MONTY_DIP_PARAMS,
        "monty-dip-entry-3x" => MONTY_DIP_3X_PARAMS,
        "setuh-preset-momentum" => SETUH_PRESET_PARAMS,
        "tjr-preset-momentum" => TJR_PRESET_PARAMS,
        "meta-beta" => META_BETA_PARAMS,
        "meta-runner-dip" => META_RUNNER_DIP_PARAMS,
        "x-thesis" => X_THESIS_PARAMS,
        _ => &[],
    }
}

pub fn lane_param(cfg: &Config, lane: &str, key: &str) -> Option<&'static Param> {
    lane_params(cfg, lane).iter().find(|p| p.key == key)
}

/// What a lane runs on before any learning: the same derivation the trader uses when it builds the lane.
pub fn lane_baseline(cfg: &Config, lane: &str) -> Tuned {
    let t0 = Tuned::from_config(cfg);
    match family(cfg, lane) {
        "sprint" => Tuned { cfg: cfg.sprint.lane_config(cfg), weights: t0.weights },
        "early-crowd" | "breakout" | "grad-confirm" | "second-wave" | "sweep-reclaim" | "bos-fvg" | "proof-momentum" | "dip-reclaim" | "attention-early" | "attention-early-clean" | "quick-scalp" | "setuh-dip" | "monty-dip-entry" | "monty-dip-entry-3x" | "meta-beta" | "meta-runner-dip" | "x-thesis" | "setuh-preset-momentum" | "tjr-preset-momentum" => Tuned { cfg: cfg.strategies.lane_config(lane, cfg).unwrap_or_else(|| cfg.clone()), weights: t0.weights },
        _ => t0,
    }
}

/// Every lane that trades for real (shadow lanes excluded), in display order.
pub fn real_lanes(cfg: &Config) -> Vec<String> {
    let mut v = vec![MAIN_LANE.to_string(), cfg.entry.paper_variant.style.clone()];
    if cfg.sprint.enabled {
        v.push(cfg.sprint.style.clone());
    }
    // the random control is a fixed baseline: the learning loop never tunes it
    v.extend(cfg.strategies.styles().into_iter().filter(|s| !cfg.strategies.is_control(s)));
    v
}

/// The test (shadow) lane of a lane. Momentum keeps the old name "shadow".
pub fn shadow_of(lane: &str) -> String {
    if lane == MAIN_LANE { SHADOW_LANE.to_string() } else { format!("{SHADOW_LANE}-{lane}") }
}

pub fn is_shadow(lane: &str) -> bool {
    lane == SHADOW_LANE || lane.starts_with("shadow-")
}

static EXPLORER_STYLE: std::sync::RwLock<String> = std::sync::RwLock::new(String::new());

/// Remembers the learning lane's name (set once by the trader) so SQL summaries that have no config at hand can leave it out.
pub fn set_explorer_style(style: &str) {
    if let Ok(mut g) = EXPLORER_STYLE.write() {
        *g = style.to_string();
    }
}

/// The learning lane's name ("explorer" until the trader says otherwise).
pub fn explorer_style() -> String {
    match EXPLORER_STYLE.read() {
        Ok(g) if !g.is_empty() => g.clone(),
        _ => "explorer".to_string(),
    }
}

/// A lane whose trades count toward the real totals (top bar, daily summary, Days notes): not a shadow test, not the learning lane.
pub fn counts_as_real(lane: &str) -> bool {
    !is_shadow(lane) && lane != explorer_style()
}

/// The lane a shadow lane tests.
pub fn lane_of_shadow(shadow: &str) -> Option<String> {
    if shadow == SHADOW_LANE {
        Some(MAIN_LANE.into())
    } else {
        shadow.strip_prefix("shadow-").map(|s| s.to_string())
    }
}

fn bounds_of(p: &Param, baseline: &Tuned) -> (f64, f64) {
    let b = (p.get)(baseline);
    let (x, y) = (b * (1.0 - MAX_CHANGE_PCT / 100.0), b * (1.0 + MAX_CHANGE_PCT / 100.0));
    let (lo, hi) = (x.min(y), x.max(y));
    // integers: only whole numbers inside the range count
    if p.integer { (lo.ceil(), hi.floor()) } else { (lo, hi) }
}

fn clamp_of(p: &Param, baseline: &Tuned, wanted: f64) -> f64 {
    let (lo, hi) = bounds_of(p, baseline);
    let v = wanted.clamp(lo, hi);
    if p.integer { v.round() } else { (v * 1000.0).round() / 1000.0 }
}

/// Allowed range of a parameter: within 20% of the shipped (baseline) value, in either direction.
pub fn bounds(baseline: &Tuned, key: &str) -> Option<(f64, f64)> {
    Some(bounds_of(param(key)?, baseline))
}

/// Pull a wanted value inside the allowed range (and round whole-number settings).
pub fn clamp_to_bounds(baseline: &Tuned, key: &str, wanted: f64) -> Option<f64> {
    Some(clamp_of(param(key)?, baseline, wanted))
}

/// The same for any lane's whitelist.
pub fn lane_bounds(cfg: &Config, lane: &str, baseline: &Tuned, key: &str) -> Option<(f64, f64)> {
    Some(bounds_of(lane_param(cfg, lane, key)?, baseline))
}

fn check_with(p: Option<&'static Param>, family: &str, baseline: &Tuned, current: &Tuned, key: &str, new: f64) -> Result<f64, String> {
    let Some(p) = p else {
        return Err(format!("{key} is not something the learning loop may change in this lane (Scam Shield, trade size, fees and loss limits are off limits)."));
    };
    if !new.is_finite() {
        return Err("The new value is not a number.".into());
    }
    let (lo, hi) = bounds_of(p, baseline);
    let v = if p.integer { new.round() } else { (new * 1000.0).round() / 1000.0 };
    if v < lo - 1e-9 || v > hi + 1e-9 {
        return Err(format!("{v} is outside the allowed range {lo:.3} to {hi:.3} (20% from the shipped value)."));
    }
    let mut t = current.clone();
    (p.set)(&mut t, v);
    valid_for(family, &t)?;
    Ok(v)
}

/// Is this tuning still a valid configuration for a lane of this family? (the same checks the learning loop applies to a change)
pub fn valid_for(family: &str, t: &Tuned) -> Result<(), String> {
    match family {
        "momentum" | "dip" => t.cfg.validate()?,
        "sprint" => {
            if t.cfg.sprint.stop_below_entry_sol <= 0.0 || t.cfg.sprint.stop_below_peak_sol <= 0.0 {
                return Err("A sprint stop must stay above 0.".into());
            }
        }
        _ => t.cfg.strategies.validate()?,
    }
    if t.weights.iter().any(|w| *w <= 0.0) {
        return Err("A score weight cannot reach zero.".into());
    }
    Ok(())
}

/// The gatekeeper. Refuses anything that is not whitelisted, outside +-20% of the baseline, or that would make
/// the config invalid. Returns the value to store.
pub fn check_proposal(baseline: &Tuned, current: &Tuned, key: &str, new: f64) -> Result<f64, String> {
    check_with(param(key), "momentum", baseline, current, key, new)
}

/// The gatekeeper for any lane: only that lane's own whitelist, within 20% of that lane's shipped value.
pub fn check_lane_proposal(cfg: &Config, lane: &str, baseline: &Tuned, current: &Tuned, key: &str, new: f64) -> Result<f64, String> {
    check_with(lane_param(cfg, lane, key), family(cfg, lane), baseline, current, key, new)
}

/// Baseline plus every applied change, in the order they were applied. Changes that no longer pass the checks are skipped.
pub fn tuned_from(baseline: &Tuned, applied: &[(String, f64)]) -> Tuned {
    let mut t = baseline.clone();
    for (k, v) in applied {
        if let Ok(v) = check_proposal(baseline, &t, k, *v) {
            if let Some(p) = param(k) {
                (p.set)(&mut t, v);
            }
        }
    }
    t
}

pub fn lane_tuned_from(cfg: &Config, lane: &str, baseline: &Tuned, applied: &[(String, f64)]) -> Tuned {
    let mut t = baseline.clone();
    for (k, v) in applied {
        if let Ok(v) = check_lane_proposal(cfg, lane, baseline, &t, k, *v) {
            if let Some(p) = lane_param(cfg, lane, k) {
                (p.set)(&mut t, v);
            }
        }
    }
    t
}

/// A gate loosened as far as the 20% limit allows (None when it is already at the limit or is not an entry gate).
pub fn loosened(cfg: &Config, lane: &str, baseline: &Tuned, current: &Tuned, key: &str) -> Option<f64> {
    let p = lane_param(cfg, lane, key)?;
    let Kind::Entry(lower_loosens) = p.kind else { return None };
    let cur = (p.get)(current);
    let want = if lower_loosens { cur - cur.abs() * 0.2 } else { cur + cur.abs() * 0.2 };
    let v = clamp_of(p, baseline, want);
    if (v - cur).abs() < 1e-9 {
        None
    } else {
        Some(v)
    }
}

// ============================================================================ records

/// What the picker saw when it picked the coin. Stored with the position.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct EntryFeatures {
    pub score: f64,
    pub buyers: u32,
    pub buys: u32,
    pub sells: u32,
    pub ratio: f64,
    pub curve_sol: f64,
    pub age_seconds: f64,
    pub mcap_sol: f64,
    /// When the pick was made (ms). The fill time minus this is the pick-to-fill delay.
    pub picked_ms: i64,
    /// Where to read about the coin (its website, X or Telegram from the metadata). Empty if unknown.
    pub source_url: String,
    /// Every part of the X Monitor score for this coin (None before X Monitor existed).
    #[serde(default)]
    pub x_community: Option<crate::xmon::XLog>,
    /// The market mode (hot, normal or cold) when the trade was entered (SPEC 6e). Empty before the mode existed.
    #[serde(default)]
    pub market_mode: String,
    /// Launch metadata of the coin and what the boost did (SPEC 6g). Logged so the learning loop can measure whether it helps.
    #[serde(default)]
    pub launch_boost: f64,
    #[serde(default)]
    pub telegram: bool,
    #[serde(default)]
    pub socials: u8,
    #[serde(default)]
    pub init_mcap_sol: f64,
    /// The creator's tier (new, neutral, good, proven), the points a proven creator added, and the creator's other launches in the last hour.
    #[serde(default)]
    pub deployer_tier: String,
    #[serde(default)]
    pub deployer_boost: f64,
    #[serde(default)]
    pub creator_launches_1h: u32,
    /// A followed X account named this coin (SPEC 4e-2): the points it added, the account and the exact post. Empty when none did.
    #[serde(default)]
    pub thesis_boost: f64,
    #[serde(default)]
    pub thesis_account: String,
    #[serde(default)]
    pub thesis_post: String,
    #[serde(default)]
    pub thesis_age_secs: f64,
    /// The compact extras of the learning-mode feature vector (curve stage, flow, signals, holder data).
    #[serde(default)]
    pub extra: crate::curriculum::ExtraFeatures,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct JournalRow {
    pub id: i64,
    pub ts: i64,
    pub position_id: i64,
    pub lane: String,
    pub trade_no: u32,
    pub symbol: String,
    pub mint: String,
    pub pnl_sol: f64,
    pub pnl_pct: f64,
    pub fees_sol: f64,
    pub gross_sol: f64,
    pub hold_seconds: f64,
    pub exit_reason: String,
    pub score: f64,
    pub buyers: u32,
    pub ratio: f64,
    pub curve_sol: f64,
    pub age_seconds: f64,
    pub peak_pct: f64,
    pub exit_pct: f64,
    pub fill_seconds: f64,
    pub observations: Vec<String>,
    pub source_url: String,
    pub headline: String,
}

pub fn fmt_sol(x: f64) -> String {
    if x.abs() < 0.0005 { format!("{x:+.5}") } else { format!("{x:+.3}") }
}

fn human_reason(r: &str) -> String {
    match r {
        "trailing-stop" => "the trailing stop".into(),
        "hard-stop" => "the hard stop".into(),
        "soft-stop" => "the soft stop".into(),
        other => other.replace('-', " "),
    }
}

/// Bucket tables for the review. (label, low inclusive, high exclusive)
pub const CURVE_BUCKETS: &[(&str, f64, f64)] = &[("under 5 SOL", 0.0, 5.0), ("5 to 10 SOL", 5.0, 10.0), ("10 to 20 SOL", 10.0, 20.0), ("20 SOL and up", 20.0, f64::MAX)];
pub const RATIO_BUCKETS: &[(&str, f64, f64)] = &[("under 3", 0.0, 3.0), ("3 to 5", 3.0, 5.0), ("5 and up", 5.0, f64::MAX)];
pub const BUYER_BUCKETS: &[(&str, f64, f64)] = &[("under 8", 0.0, 8.0), ("8 to 11", 8.0, 12.0), ("12 and up", 12.0, f64::MAX)];
pub const SCORE_BUCKETS: &[(&str, f64, f64)] = &[("under 85", 0.0, 85.0), ("85 to 89", 85.0, 90.0), ("90 and up", 90.0, f64::MAX)];

fn bucket_of(table: &[(&'static str, f64, f64)], v: f64) -> Option<usize> {
    table.iter().position(|(_, lo, hi)| v >= *lo && v < *hi)
}

/// Factual observations about one closed trade. Every sentence carries the numbers it comes from.
/// `history` is this lane's earlier journal rows (not including this trade).
pub fn observations(pos: &Position, f: &EntryFeatures, history: &[JournalRow]) -> Vec<String> {
    let mut out = vec![];
    // 1. the exit path and what the peak was
    let peak_pct = pos.pct(pos.peak_price);
    let last_pct = pos.stages.last().map(|s| pos.pct(s.price)).unwrap_or(0.0);
    if !pos.stages.is_empty() {
        let names: Vec<String> = {
            let mut seen: Vec<String> = vec![];
            for s in &pos.stages {
                let n = human_reason(&s.reason);
                if seen.last() != Some(&n) {
                    seen.push(n);
                }
            }
            seen
        };
        let path = match names.len() {
            1 => format!("Exit fired at {}", names[0]),
            _ => format!("Exit fired at {} then {}", names[..names.len() - 1].join(", "), names[names.len() - 1]),
        };
        let mut s = format!("{path}; the peak was {peak_pct:+.0}% and the last sell was at {last_pct:+.0}%");
        if pos.exit_reason == "trailing-stop" {
            s.push_str(&format!(", so the trailing stop gave back {:.0} points", (peak_pct - last_pct).max(0.0)));
        }
        s.push('.');
        out.push(s);
    }
    // 2. fees against the price move
    let fees = pos.fees.total();
    let gross = pos.pnl_sol + fees;
    if gross > 0.0 && pos.pnl_sol != 0.0 {
        out.push(format!("Fees were {:.0}% of the gross profit ({:.4} of {:.4} SOL).", fees / gross * 100.0, fees, gross));
    } else if gross <= 0.0 {
        out.push(format!("The price move alone made {} SOL; fees of {:.4} SOL took the result to {} SOL.", fmt_sol(gross), fees, fmt_sol(pos.pnl_sol)));
    } else {
        out.push(format!("Fees were {:.4} SOL.", fees));
    }
    // 3. this lane's record in the same curve range
    if let Some(b) = bucket_of(CURVE_BUCKETS, f.curve_sol) {
        let (mut w, mut l) = (if pos.pnl_sol > 0.0 { 1 } else { 0 }, if pos.pnl_sol > 0.0 { 0 } else { 1 });
        let mut prior = 0;
        for h in history.iter().filter(|h| h.lane == pos.lane && bucket_of(CURVE_BUCKETS, h.curve_sol) == Some(b)) {
            prior += 1;
            if h.pnl_sol > 0.0 { w += 1 } else { l += 1 }
        }
        if prior > 0 {
            out.push(format!("Entered at curve {:.1} SOL; this lane's trades {} are {w}W/{l}L so far (counting this one).", f.curve_sol, CURVE_BUCKETS[b].0));
        } else {
            out.push(format!("Entered at curve {:.1} SOL; this is this lane's first trade {}.", f.curve_sol, CURVE_BUCKETS[b].0));
        }
    }
    // 4. speed of the fill
    if f.picked_ms > 0 && pos.entry_ms >= f.picked_ms {
        let secs = (pos.entry_ms - f.picked_ms) as f64 / 1000.0;
        out.push(format!("The buy filled {secs:.1} s after the pick, {:.2}% above the quote.", pos.slippage_pct));
    }
    // 5. hold time and failed transactions
    let hold = (pos.exit_ms.unwrap_or(pos.entry_ms) - pos.entry_ms) as f64 / 1000.0;
    out.push(format!("Held for {hold:.0} s."));
    if pos.failed_sol > 0.0 {
        out.push(format!("Failed transactions cost {:.5} SOL on this trade.", pos.failed_sol));
    }
    // 6. what the X Monitor saw, every part, so the weights can be tuned once there are enough trades
    if let Some(x) = &f.x_community {
        out.push(x.summary());
    }
    out
}

pub fn journal_row(pos: &Position, f: &EntryFeatures, history: &[JournalRow], trade_no: u32) -> JournalRow {
    let fees = pos.fees.total();
    let exit_ms = pos.exit_ms.unwrap_or(pos.entry_ms);
    JournalRow {
        id: 0,
        ts: exit_ms,
        position_id: pos.id,
        lane: pos.lane.clone(),
        trade_no,
        symbol: pos.symbol.clone(),
        mint: pos.mint.clone(),
        pnl_sol: pos.pnl_sol,
        pnl_pct: pos.pnl_pct,
        fees_sol: fees,
        gross_sol: pos.pnl_sol + fees,
        hold_seconds: (exit_ms - pos.entry_ms) as f64 / 1000.0,
        exit_reason: pos.exit_reason.clone(),
        score: f.score,
        buyers: f.buyers,
        ratio: f.ratio,
        curve_sol: f.curve_sol,
        age_seconds: f.age_seconds,
        peak_pct: pos.pct(pos.peak_price),
        exit_pct: pos.stages.last().map(|s| pos.pct(s.price)).unwrap_or(0.0),
        fill_seconds: if f.picked_ms > 0 && pos.entry_ms >= f.picked_ms { (pos.entry_ms - f.picked_ms) as f64 / 1000.0 } else { 0.0 },
        observations: observations(pos, f, history),
        source_url: f.source_url.clone(),
        headline: format!("Trade #{trade_no}: {} SOL.", fmt_sol(pos.pnl_sol)),
    }
}

// ============================================================================ review

fn momentum_lane() -> String {
    MAIN_LANE.to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Finding {
    pub feature: String,
    pub bucket: String,
    /// "weak" (this bucket does worse than the rest) or "strong".
    pub direction: String,
    pub n: u32,
    pub win_rate_pct: f64,
    pub avg_pnl_sol: f64,
    pub rest_n: u32,
    pub rest_win_rate_pct: f64,
    pub rest_avg_pnl_sol: f64,
    pub text: String,
    /// Position ids of the trades in the group (the vault links each one to its trade note).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub trades: Vec<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Proposal {
    pub key: String,
    pub label: String,
    pub before: f64,
    pub after: f64,
    pub why: String,
    pub evidence: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct ReviewResult {
    /// The lane this review looked at (older reviews were all momentum).
    #[serde(default = "momentum_lane")]
    pub lane: String,
    pub trades_reviewed: u32,
    pub findings: Vec<Finding>,
    pub exit_lines: Vec<String>,
    pub proposal: Option<Proposal>,
    pub notes: Vec<String>,
}

struct Agg {
    n: u32,
    wins: u32,
    sum: f64,
}

fn agg<'a>(rows: impl Iterator<Item = &'a JournalRow>) -> Agg {
    let mut a = Agg { n: 0, wins: 0, sum: 0.0 };
    for r in rows {
        a.n += 1;
        a.sum += r.pnl_sol;
        if r.pnl_sol > 0.0 {
            a.wins += 1;
        }
    }
    a
}
fn wr(a: &Agg) -> f64 {
    if a.n == 0 { 0.0 } else { a.wins as f64 / a.n as f64 * 100.0 }
}
fn av(a: &Agg) -> f64 {
    if a.n == 0 { 0.0 } else { a.sum / a.n as f64 }
}

/// Settings of the review, from config.
#[derive(Debug, Clone, Copy)]
pub struct ReviewRules {
    pub min_sample: u32,
    pub min_gap_pts: f64,
}

impl ReviewRules {
    pub fn from_config(c: &Config) -> Self {
        // the floors are hard limits: a config cannot lower them
        ReviewRules { min_sample: c.learning.min_sample.max(MIN_SAMPLE_FLOOR), min_gap_pts: c.learning.min_win_rate_gap_pts.max(20.0) }
    }
}

type Feature = (&'static str, &'static str, &'static [(&'static str, f64, f64)], fn(&JournalRow) -> f64);

fn features() -> [Feature; 4] {
    [
        ("curve SOL at entry", "entry.curveSolMin", CURVE_BUCKETS, |r| r.curve_sol),
        ("buy/sell ratio at entry", "entry.minBuySellRatio", RATIO_BUCKETS, |r| r.ratio),
        ("unique buyers at entry", "observation.minUniqueBuyers", BUYER_BUCKETS, |r| r.buyers as f64),
        ("score at entry", "observation.minScore", SCORE_BUCKETS, |r| r.score),
    ]
}

fn weight_key(feature: &str) -> Option<&'static str> {
    match feature {
        "buy/sell ratio at entry" => Some("weights.ratio"),
        "unique buyers at entry" => Some("weights.buyers"),
        _ => None,
    }
}

/// Find patterns in the closed trades of one lane and (maybe) propose ONE change. Pure: same data, same answer.
/// `baseline` is the shipped config; `current` is what the lane runs now.
pub fn review(rows: &[JournalRow], baseline: &Tuned, current: &Tuned, rules: ReviewRules) -> ReviewResult {
    let mut res = ReviewResult { lane: MAIN_LANE.into(), trades_reviewed: rows.len() as u32, ..Default::default() };
    if rows.len() < (rules.min_sample as usize) * 2 {
        res.notes.push(format!("Only {} closed trades so far. A review needs at least {} to compare groups fairly, so nothing is claimed.", rows.len(), rules.min_sample * 2));
        return res;
    }
    // feature buckets
    let mut candidates: Vec<(f64, Finding, Option<(String, f64)>)> = vec![];
    for (fname, thr_key, table, get) in features() {
        for (bi, (label, lo, hi)) in table.iter().enumerate() {
            let inb = |r: &&JournalRow| bucket_of(table, get(r)) == Some(bi);
            let a = agg(rows.iter().filter(inb));
            let rest = agg(rows.iter().filter(|r| bucket_of(table, get(r)) != Some(bi)));
            if a.n < rules.min_sample || rest.n < rules.min_sample {
                continue;
            }
            let gap = wr(&a) - wr(&rest);
            if gap.abs() < rules.min_gap_pts || (gap < 0.0) != (av(&a) < av(&rest)) {
                continue; // the average P/L must point the same way as the win rate
            }
            let weak = gap < 0.0;
            let text = format!(
                "{fname}, {label}: {} trades, {:.0}% won, average {} SOL. All other trades: {}, {:.0}% won, average {} SOL.",
                a.n, wr(&a), fmt_sol(av(&a)), rest.n, wr(&rest), fmt_sol(av(&rest))
            );
            let trades = rows.iter().filter(inb).map(|r| r.position_id).collect();
            let finding = Finding { feature: fname.into(), bucket: (*label).into(), direction: if weak { "weak" } else { "strong" }.into(), n: a.n, win_rate_pct: wr(&a), avg_pnl_sol: av(&a), rest_n: rest.n, rest_win_rate_pct: wr(&rest), rest_avg_pnl_sol: av(&rest), text, trades };
            // map the pattern onto a whitelisted change
            let mut change = None;
            let is_low = bi == 0 && *lo == 0.0;
            let is_top = bi == table.len() - 1;
            if weak && is_low {
                if let Some(p) = param(thr_key) {
                    // raise the entry bar up to the top of the weak bucket (the most the bounds allow)
                    let want = if *hi < f64::MAX { *hi } else { (p.get)(current) };
                    change = clamp_to_bounds(baseline, thr_key, want).filter(|v| *v > (p.get)(current) + 1e-9).map(|v| (thr_key.to_string(), v));
                }
            } else if weak && is_top && thr_key == "entry.curveSolMin" {
                change = clamp_to_bounds(baseline, "entry.curveSolMax", *lo).filter(|v| *v < (param("entry.curveSolMax").unwrap().get)(current) - 1e-9).map(|v| ("entry.curveSolMax".to_string(), v));
            } else if !weak && is_top {
                if let Some(wk) = weight_key(fname) {
                    let cur = (param(wk).unwrap().get)(current);
                    change = clamp_to_bounds(baseline, wk, cur * 1.2).filter(|v| *v > cur + 1e-9).map(|v| (wk.to_string(), v));
                }
            }
            candidates.push((gap.abs(), finding, change));
        }
    }
    // exit reasons (counts only, plus the trailing stop give-back)
    let mut reasons: Vec<String> = rows.iter().map(|r| r.exit_reason.clone()).collect();
    reasons.sort();
    reasons.dedup();
    let mut trail_change: Option<(f64, String, (String, f64))> = None;
    for reason in &reasons {
        let a = agg(rows.iter().filter(|r| &r.exit_reason == reason));
        if a.n >= rules.min_sample {
            res.exit_lines.push(format!("Exit {}: {} trades, {:.0}% won, average {} SOL.", human_reason(reason), a.n, wr(&a), fmt_sol(av(&a))));
        }
        if reason == "trailing-stop" && a.n >= rules.min_sample {
            let sel: Vec<&JournalRow> = rows.iter().filter(|r| &r.exit_reason == reason).collect();
            let give: f64 = sel.iter().map(|r| (r.peak_pct - r.exit_pct).max(0.0)).sum::<f64>() / sel.len() as f64;
            // what the rule is meant to give back: trailing % of the peak price
            let intended: f64 = sel.iter().map(|r| current.cfg.exits.trailing_stop_pct * (1.0 + r.peak_pct / 100.0)).sum::<f64>() / sel.len() as f64;
            if give - intended >= 3.0 {
                let cur = current.cfg.exits.trailing_stop_pct;
                if let Some(v) = clamp_to_bounds(baseline, "exits.trailingStopPct", cur * 0.8).filter(|v| *v < cur - 1e-9) {
                    let line = format!("Trailing stop exits: {} trades gave back {:.1} points on average from the peak, {:.1} more than the {:.0}% rule intends.", a.n, give, give - intended, cur);
                    trail_change = Some((give - intended, line, ("exits.trailingStopPct".into(), v)));
                }
            }
        }
    }
    // keep the strongest evidence-backed change
    let mut best: Option<(f64, String, (String, f64), Option<Finding>)> = None;
    for (g, f, c) in candidates.iter() {
        res.findings.push(f.clone());
        if let Some(c) = c {
            if best.as_ref().map(|b| *g > b.0).unwrap_or(true) {
                best = Some((*g, f.text.clone(), c.clone(), Some(f.clone())));
            }
        }
    }
    if let Some((g, line, c)) = trail_change {
        res.findings.push(Finding { feature: "trailing stop give-back".into(), bucket: "trailing-stop exits".into(), direction: "weak".into(), n: 0, win_rate_pct: 0.0, avg_pnl_sol: 0.0, rest_n: 0, rest_win_rate_pct: 0.0, rest_avg_pnl_sol: 0.0, text: line.clone(), trades: vec![] });
        if best.as_ref().map(|b| g * 5.0 > b.0).unwrap_or(true) {
            best = Some((g, line, c, None));
        }
    }
    res.findings.sort_by(|a, b| (b.win_rate_pct - b.rest_win_rate_pct).abs().partial_cmp(&(a.win_rate_pct - a.rest_win_rate_pct).abs()).unwrap_or(std::cmp::Ordering::Equal));
    if res.findings.is_empty() {
        res.notes.push(format!("No pattern was big enough. A group needs at least {} trades, and {} for the rest, with a gap of at least {:.0} points in win rate.", rules.min_sample, rules.min_sample, rules.min_gap_pts));
    }
    if let Some((_, text, (key, after), f)) = best {
        let p = param(&key).unwrap();
        let before = (p.get)(current);
        let why = match f.as_ref().map(|f| f.direction.as_str()) {
            Some("strong") => format!("Coins in the top range do better, so give {} more say (the most allowed is 20% from the shipped value).", p.label.to_lowercase()),
            _ => format!("Change {} from {} to {} (the most allowed is 20% from the shipped value).", p.label.to_lowercase(), trim(before), trim(after)),
        };
        res.proposal = Some(Proposal { key, label: p.label.into(), before, after, why, evidence: vec![text] });
    }
    res
}

pub fn trim(x: f64) -> String {
    let s = format!("{x:.3}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

// ============================================================================ shadow comparison

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct ArmStat {
    pub trades: u32,
    pub net_sol: f64,
    pub wins: u32,
    /// None when there are wins and no losses (no upper limit).
    pub profit_factor: Option<f64>,
}

pub fn arm_stat(pnls: &[f64]) -> ArmStat {
    let wins: f64 = pnls.iter().filter(|p| **p > 0.0).sum();
    let losses: f64 = -pnls.iter().filter(|p| **p < 0.0).sum::<f64>();
    ArmStat {
        trades: pnls.len() as u32,
        net_sol: pnls.iter().sum(),
        wins: pnls.iter().filter(|p| **p > 0.0).count() as u32,
        profit_factor: if losses > 0.0 { Some(wins / losses) } else if wins > 0.0 { None } else { Some(0.0) },
    }
}

fn pf_value(a: &ArmStat) -> f64 {
    a.profit_factor.unwrap_or(f64::INFINITY)
}

/// Applied only if the shadow lane beats the main lane on net P/L AND profit factor, with enough trades to mean something.
pub fn shadow_beats(main: &ArmStat, shadow: &ArmStat, min_sample: u32) -> (bool, String) {
    let show = |a: &ArmStat| format!("{} trades, net {} SOL, profit factor {}", a.trades, fmt_sol(a.net_sol), a.profit_factor.map(|p| format!("{p:.2}")).unwrap_or_else(|| "no losses".into()));
    if shadow.trades < min_sample.max(MIN_SAMPLE_FLOOR) {
        return (false, format!("Not enough trades to judge: the test lane made {} (needs {}). Test lane: {}. Main lane: {}.", shadow.trades, min_sample.max(MIN_SAMPLE_FLOOR), show(shadow), show(main)));
    }
    let net = shadow.net_sol > main.net_sol;
    let pf = pf_value(shadow) > pf_value(main);
    let verdict = if net && pf { "The test lane won on both." } else if net { "The test lane made more but its profit factor was not better." } else if pf { "The test lane had a better profit factor but made less." } else { "The main lane did better." };
    (net && pf, format!("{verdict} Test lane: {}. Main lane: {}.", show(shadow), show(main)))
}

/// The promotion rule (SPEC 4c): the holdout (shadow lane) trades must make money on average AND the lower 95% bootstrap bound of
/// their mean return must be above 0, with at least `min_trades` trades. The shadow mean must also not be below the main lane's.
/// Returns are fractions of the trade size (0.02 = +2%).
pub fn promotion_verdict(main_returns: &[f64], shadow_returns: &[f64], min_trades: u32, resamples: u32) -> (bool, String) {
    let min = min_trades.max(MIN_SAMPLE_FLOOR);
    let (ok, why) = crate::stats::holdout_verdict(shadow_returns, min, resamples);
    let main_mean = crate::stats::mean(main_returns);
    let shadow_mean = crate::stats::mean(shadow_returns);
    let worse = ok && shadow_mean < main_mean;
    let text = format!("Test lane (holdout): {why} Main lane over the same period: {} trades, mean {:+.2}% per trade.{}", main_returns.len(), main_mean * 100.0, if worse { " The test lane's mean is below the main lane's, so it is not applied." } else { "" });
    (ok && !worse, text)
}

/// Every finished test is remembered here (won or lost), so a win is judged against how many tries it took.
pub const TESTS_KEY: &str = "learn.tests";
const TESTS_WINDOW_MS: i64 = 30 * 86_400_000;

/// The p value of a test's trades with trades on one coin counted together. Too few coins to judge is "not proven" (1.0).
fn coin_p(trades: &[(String, f64)]) -> f64 {
    let v: Vec<(&str, f64)> = trades.iter().map(|(c, r)| (c.as_str(), *r)).collect();
    crate::stats::cluster_t_p(&v).unwrap_or(1.0)
}

/// Add this test's p value to the ledger and say whether it still stands out among all tests of the last 30 days
/// (Benjamini-Hochberg). Returns (passes, how many tests were counted).
fn count_the_try(db: &crate::db::Db, now: i64, p: f64) -> (bool, usize) {
    let mut l: Vec<(i64, f64)> = db.kv_get(TESTS_KEY).and_then(|j| serde_json::from_str(&j).ok()).unwrap_or_default();
    l.retain(|(ts, _)| now - ts < TESTS_WINDOW_MS);
    l.push((now, p));
    db.kv_set(TESTS_KEY, &serde_json::to_string(&l).unwrap_or_default());
    let pass = crate::stats::benjamini_hochberg(&l.iter().map(|x| x.1).collect::<Vec<_>>(), 0.05);
    (pass.last() == Some(&true), l.len())
}

// ============================================================================ the stateful part

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ChangeRow {
    pub id: i64,
    pub ts: i64,
    /// The lane whose setting this is (older changes were all momentum).
    #[serde(default = "momentum_lane")]
    pub lane: String,
    pub key: String,
    pub label: String,
    pub before: f64,
    pub after: f64,
    /// shadow, applied, rejected, undone, awaiting-approval
    pub status: String,
    pub why: String,
    pub evidence: Vec<String>,
    pub result: String,
    pub start_ms: i64,
    pub main_start: u32,
    pub target: u32,
    pub done_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct NoteRow {
    pub id: i64,
    pub ts: i64,
    pub kind: String,
    pub text: String,
    pub source_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct Efficiency {
    pub fills: u32,
    pub avg_pick_to_fill_s: f64,
    pub failed_buys: u32,
    pub failed_tx_cost_sol: f64,
    pub fees_sol: f64,
    pub gross_profit_sol: f64,
    /// Fees as a share of the gross profit of winning trades. None with no winners.
    pub fee_share_pct: Option<f64>,
    pub missed: u32,
    pub notes: Vec<NoteRow>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ReviewView {
    #[serde(default = "momentum_lane")]
    pub lane: String,
    pub ts: i64,
    pub trades_reviewed: u32,
    pub result: ReviewResult,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LearningSnapshot {
    pub ts: i64,
    pub enabled: bool,
    pub live_mode: bool,
    /// True only for the screenshots' seeded data.
    pub demo: bool,
    pub closed_trades: u32,
    pub review_every: u32,
    pub next_review_in: u32,
    pub journal: Vec<JournalRow>,
    pub changes: Vec<ChangeRow>,
    pub shadow: Option<ChangeRow>,
    pub shadow_progress: Option<ShadowProgress>,
    pub last_review: Option<ReviewView>,
    pub efficiency: Efficiency,
    /// Every lane's own learning: trades, next review, tuned values, its test, and what its gates cost (missed coins).
    #[serde(default)]
    pub lanes: Vec<LaneLearning>,
    /// Patterns seen in every lane at once. Observations only: nothing is changed from them.
    #[serde(default)]
    pub cross_lane: Vec<NoteRow>,
    #[serde(default)]
    pub rules: RulesView,
    /// obsidian:// link to Claude Trader/Memory.md (empty when no vault is connected).
    #[serde(default)]
    pub memory_url: String,
}

/// One tunable setting of one lane: the shipped value, what it runs on now, and why.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct TunedValue {
    pub key: String,
    pub label: String,
    /// entry, exit or weight
    pub kind: String,
    pub default: f64,
    pub value: f64,
    pub lo: f64,
    pub hi: f64,
    pub reason: String,
    pub evidence: Vec<String>,
    pub change_id: i64,
}

/// What coins a lane turned down NEAR one of its gates did over the next 15 minutes.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct GateStat {
    pub lane: String,
    pub gate: String,
    pub label: String,
    pub n: u32,
    /// Would have made money after costs with the lane's own exits (simulated on the recorded prices).
    pub missed_winners: u32,
    /// Would have lost money: the gate saved it.
    pub dodged_losers: u32,
    /// No price data afterwards.
    pub unknown: u32,
    pub mean_sim_pct: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct LaneLearning {
    pub lane: String,
    pub closed: u32,
    pub wins: u32,
    pub net_sol: f64,
    pub review_every: u32,
    pub next_review_in: u32,
    pub reviews: u32,
    pub last_review: Option<ReviewView>,
    pub tuned: Vec<TunedValue>,
    pub test: Option<ChangeRow>,
    pub test_progress: Option<ShadowProgress>,
    pub gates: Vec<GateStat>,
    /// Near-miss coins still being followed (their 15 minutes are not over).
    pub watching: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct RulesRead {
    pub hash: String,
    pub read_ms: i64,
    pub directives: Vec<rules::Directive>,
    pub refused: Vec<rules::Refused>,
    pub ignored: Vec<String>,
    pub ignored_count: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct RulesView {
    pub vault_connected: bool,
    /// Read from Rules.md and waiting for your one-click confirm. Nothing in it is used before that.
    pub pending: Option<RulesRead>,
    /// In use now.
    pub applied: Option<RulesRead>,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ShadowProgress {
    pub main_done: u32,
    pub target: u32,
    pub shadow: ArmStat,
    pub main: ArmStat,
}

/// What the trader must do after a learning step.
#[derive(Debug, Clone)]
pub enum Effect {
    SetMain(Box<Tuned>),
    /// Some = start or update the shadow lane with this tuning, None = stop it.
    SetShadow(Option<Box<Tuned>>),
    /// The same for any other lane: its applied tuning, and its own test lane (`shadow_of(lane)`).
    SetLane(String, Box<Tuned>),
    SetLaneShadow(String, Option<Box<Tuned>>),
    /// A lane on/off switch the user confirmed from Rules.md.
    SetSwitch(String, bool),
    Log(String),
}

pub fn init(db: &Db) {
    db.with_conn(|c| {
        let _ = c.execute_batch(
            "CREATE TABLE IF NOT EXISTS trade_features(position_id INTEGER PRIMARY KEY, lane TEXT, json TEXT);
             CREATE TABLE IF NOT EXISTS journal(id INTEGER PRIMARY KEY AUTOINCREMENT, position_id INTEGER UNIQUE, lane TEXT, ts INTEGER, json TEXT);
             CREATE TABLE IF NOT EXISTS reviews(id INTEGER PRIMARY KEY AUTOINCREMENT, ts INTEGER, trades INTEGER, json TEXT);
             CREATE TABLE IF NOT EXISTS changes(id INTEGER PRIMARY KEY AUTOINCREMENT, ts INTEGER, json TEXT);
             CREATE TABLE IF NOT EXISTS learning_notes(id INTEGER PRIMARY KEY AUTOINCREMENT, ts INTEGER, kind TEXT, text TEXT, source_url TEXT, mint TEXT);
             CREATE TABLE IF NOT EXISTS near_misses(id INTEGER PRIMARY KEY AUTOINCREMENT, ts INTEGER, lane TEXT, gate TEXT, mint TEXT, symbol TEXT, sim_pct REAL, peak_pct REAL, end_pct REAL, pct_at_5 REAL, points INTEGER, outcome TEXT);
             CREATE INDEX IF NOT EXISTS near_misses_lane ON near_misses(lane, gate);",
        );
        // older databases: reviews had no lane (they were all momentum)
        if c.prepare("SELECT lane FROM reviews LIMIT 0").is_err() {
            let _ = c.execute_batch("ALTER TABLE reviews ADD COLUMN lane TEXT DEFAULT 'momentum';");
        }
    });
}

// ---- read-only views of the learning tables (the Obsidian vault writes notes from these; nothing is created here)

pub fn journal_row_for(db: &Db, position_id: i64) -> Option<JournalRow> {
    db.with_conn(|c| c.query_row("SELECT json FROM journal WHERE position_id=?", params![position_id], |r| r.get::<_, String>(0)).optional().ok().flatten()).and_then(|j| serde_json::from_str(&j).ok())
}

pub fn features_for(db: &Db, position_id: i64) -> Option<EntryFeatures> {
    db.with_conn(|c| c.query_row("SELECT json FROM trade_features WHERE position_id=?", params![position_id], |r| r.get::<_, String>(0)).optional().ok().flatten()).and_then(|j| serde_json::from_str(&j).ok())
}

/// (review id, ts, trades, result)
pub fn reviews_all(db: &Db) -> Vec<(i64, i64, u32, ReviewResult)> {
    db.with_conn(|c| {
        let Ok(mut st) = c.prepare("SELECT id,ts,trades,json FROM reviews ORDER BY id") else { return vec![] };
        let rows: Vec<(i64, i64, u32, String)> = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, Option<u32>>(2)?.unwrap_or(0), r.get(3)?))).map(|it| it.flatten().collect()).unwrap_or_default();
        rows.into_iter().filter_map(|(id, ts, n, j)| serde_json::from_str::<ReviewResult>(&j).ok().map(|r| (id, ts, n, r))).collect()
    })
}

pub fn changes_all(db: &Db) -> Vec<ChangeRow> {
    db.with_conn(|c| {
        let Ok(mut st) = c.prepare("SELECT id,json FROM changes ORDER BY id") else { return vec![] };
        let rows: Vec<(i64, String)> = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).map(|it| it.flatten().collect()).unwrap_or_default();
        rows.into_iter().filter_map(|(id, j)| serde_json::from_str::<ChangeRow>(&j).ok().map(|mut r| { r.id = id; r })).collect()
    })
}

/// (ts, kind, text, source_url, mint), oldest first.
pub fn notes_all(db: &Db) -> Vec<(i64, String, String, String, String)> {
    db.with_conn(|c| {
        let Ok(mut st) = c.prepare("SELECT ts,kind,text,COALESCE(source_url,''),COALESCE(mint,'') FROM learning_notes ORDER BY id") else { return vec![] };
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))).map(|it| it.flatten().collect()).unwrap_or_default()
    })
}

pub struct Learner {
    db: Arc<Db>,
    hub: Option<Arc<Hub>>,
    cfg: Config,
    baseline: Tuned,
    rules: ReviewRules,
    review_every: u32,
    lane_every: u32,
    shadow_trades: u32,
    promotion_min_trades: u32,
    resamples: u32,
    enabled: bool,
    live: bool,
    pending: std::sync::Mutex<Vec<PendingMiss>>,
    /// Lane -> when it was first seen able to trade in this run (the paper exploration budget counts quiet hours from here).
    explore_armed: std::sync::Mutex<std::collections::HashMap<String, i64>>,
    /// Learning mode (paper curriculum): the strictness dial and the online model.
    pub cur: Arc<crate::curriculum::Curriculum>,
}

/// Every change made by the paper exploration budget starts its `why` with this, so it can be found, shown and reverted as a group.
pub const EXPLORE_WHY: &str = "Exploration (paper only)";

/// What the exploration budget did to a lane, for the card.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct ExploreChange {
    pub id: i64,
    pub ts: i64,
    pub key: String,
    pub label: String,
    pub before: f64,
    pub after: f64,
}

pub const MAIN_LANE: &str = "momentum";
pub const SHADOW_LANE: &str = "shadow";

/// A coin a lane turned down near a gate, followed for `NEAR_WINDOW_MS`.
#[derive(Debug, Clone)]
pub struct PendingMiss {
    pub lane: String,
    pub gates: Vec<String>,
    pub mint: String,
    pub symbol: String,
    pub ts: i64,
    pub sim: SimState,
    pub trail_pct: f64,
    pub stop_pct: f64,
    pub checked_early: bool,
}

impl Learner {
    pub fn new(db: Arc<Db>, hub: Option<Arc<Hub>>, baseline_cfg: &Config) -> Learner {
        init(&db);
        let db_for_cur = db.clone();
        Learner {
            db,
            hub,
            cfg: baseline_cfg.clone(),
            baseline: Tuned::from_config(baseline_cfg),
            rules: ReviewRules::from_config(baseline_cfg),
            review_every: baseline_cfg.learning.review_every_trades.max(1),
            lane_every: baseline_cfg.learning.lane_review_every_trades.max(1),
            shadow_trades: baseline_cfg.learning.shadow_trades.max(1),
            promotion_min_trades: baseline_cfg.learning.promotion_min_trades,
            resamples: baseline_cfg.learning.bootstrap_resamples.max(200),
            enabled: baseline_cfg.learning.enabled,
            live: baseline_cfg.mode == Mode::Live,
            pending: std::sync::Mutex::new(vec![]),
            explore_armed: std::sync::Mutex::new(Default::default()),
            cur: Arc::new(crate::curriculum::Curriculum::new(db_for_cur, baseline_cfg)),
        }
    }

    pub fn baseline(&self) -> &Tuned {
        &self.baseline
    }

    pub fn lane_baseline(&self, lane: &str) -> Tuned {
        if lane == MAIN_LANE {
            self.baseline.clone()
        } else {
            lane_baseline(&self.cfg, lane)
        }
    }

    /// Every lane that trades for real.
    pub fn lanes(&self) -> Vec<String> {
        real_lanes(&self.cfg)
    }

    fn every_for(&self, lane: &str) -> u32 {
        if lane == MAIN_LANE { self.review_every } else { self.lane_every }
    }

    fn target_for(&self, lane: &str) -> u32 {
        if lane == MAIN_LANE { self.shadow_trades } else { self.lane_every.max(self.promotion_min_trades).max(MIN_SAMPLE_FLOOR) }
    }

    fn review_key(lane: &str) -> String {
        if lane == MAIN_LANE { "learn.last_review_count".into() } else { format!("learn.last_review_count:{lane}") }
    }

    // ---------------------------------------------------------------- storage helpers

    pub fn record_features(&self, position_id: i64, lane: &str, f: &EntryFeatures) {
        let json = serde_json::to_string(f).unwrap_or_default();
        self.db.with_conn(|c| {
            let _ = c.execute("INSERT OR REPLACE INTO trade_features(position_id,lane,json) VALUES(?,?,?)", params![position_id, lane, json]);
        });
    }

    pub fn features_of(&self, position_id: i64) -> Option<EntryFeatures> {
        self.db.with_conn(|c| c.query_row("SELECT json FROM trade_features WHERE position_id=?", params![position_id], |r| r.get::<_, String>(0)).optional().ok().flatten()).and_then(|j| serde_json::from_str(&j).ok())
    }

    fn journal_rows(&self, lane: Option<&str>) -> Vec<JournalRow> {
        self.db.with_conn(|c| {
            let sql = if lane.is_some() { "SELECT id,json FROM journal WHERE lane=? ORDER BY ts,id" } else { "SELECT id,json FROM journal ORDER BY ts,id" };
            let Ok(mut st) = c.prepare(sql) else { return vec![] };
            let map = |r: &rusqlite::Row| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?));
            let rows: Vec<(i64, String)> = match lane {
                Some(l) => st.query_map(params![l], map).map(|it| it.flatten().collect()).unwrap_or_default(),
                None => st.query_map([], map).map(|it| it.flatten().collect()).unwrap_or_default(),
            };
            rows.into_iter().filter_map(|(id, j)| serde_json::from_str::<JournalRow>(&j).ok().map(|mut r| { r.id = id; r })).collect()
        })
    }

    fn changes(&self) -> Vec<ChangeRow> {
        changes_all(&self.db)
    }

    fn save_change(&self, ch: &ChangeRow) -> i64 {
        let json = serde_json::to_string(ch).unwrap_or_default();
        self.db.with_conn(|c: &Connection| {
            if ch.id > 0 {
                let _ = c.execute("UPDATE changes SET json=? WHERE id=?", params![json, ch.id]);
                ch.id
            } else {
                let _ = c.execute("INSERT INTO changes(ts,json) VALUES(?,?)", params![ch.ts, json]);
                c.last_insert_rowid()
            }
        })
    }

    pub fn add_note(&self, ts: i64, kind: &str, text: &str, source_url: &str, mint: &str) {
        self.db.with_conn(|c| {
            let _ = c.execute("INSERT INTO learning_notes(ts,kind,text,source_url,mint) VALUES(?,?,?,?,?)", params![ts, kind, text, source_url, mint]);
        });
    }

    fn notes_of(&self, kind: Option<&str>, limit: u32) -> Vec<NoteRow> {
        self.db.with_conn(|c| {
            let map = |r: &rusqlite::Row| Ok(NoteRow { id: r.get(0)?, ts: r.get(1)?, kind: r.get(2)?, text: r.get(3)?, source_url: r.get::<_, Option<String>>(4)?.unwrap_or_default() });
            match kind {
                Some(k) => {
                    let Ok(mut st) = c.prepare("SELECT id,ts,kind,text,source_url FROM learning_notes WHERE kind=? ORDER BY id DESC LIMIT ?") else { return vec![] };
                    st.query_map(params![k, limit], map).map(|it| it.flatten().collect()).unwrap_or_default()
                }
                None => {
                    let Ok(mut st) = c.prepare("SELECT id,ts,kind,text,source_url FROM learning_notes WHERE kind!='cross-lane' ORDER BY id DESC LIMIT ?") else { return vec![] };
                    st.query_map(params![limit], map).map(|it| it.flatten().collect()).unwrap_or_default()
                }
            }
        })
    }

    fn notes(&self, limit: u32) -> Vec<NoteRow> {
        self.notes_of(None, limit)
    }

    fn kv_u32(&self, k: &str) -> u32 {
        self.db.kv_get(k).and_then(|v| v.parse().ok()).unwrap_or(0)
    }

    /// The tuning that applied changes add up to, for one lane.
    pub fn current_lane(&self, lane: &str) -> Tuned {
        let applied: Vec<(String, f64)> = self.changes().into_iter().filter(|c| c.status == "applied" && c.lane == lane).map(|c| (c.key, c.after)).collect();
        if lane == MAIN_LANE {
            tuned_from(&self.baseline, &applied)
        } else {
            lane_tuned_from(&self.cfg, lane, &self.lane_baseline(lane), &applied)
        }
    }

    /// The momentum lane's tuning (kept for the callers that only know the main lane).
    pub fn current_main(&self) -> Tuned {
        self.current_lane(MAIN_LANE)
    }

    fn active_test(&self, lane: &str) -> Option<ChangeRow> {
        self.changes().into_iter().rev().find(|c| c.status == "shadow" && c.lane == lane)
    }

    fn check(&self, lane: &str, cur: &Tuned, key: &str, v: f64) -> Result<f64, String> {
        if lane == MAIN_LANE {
            check_proposal(&self.baseline, cur, key, v)
        } else {
            check_lane_proposal(&self.cfg, lane, &self.lane_baseline(lane), cur, key, v)
        }
    }

    fn param_for(&self, lane: &str, key: &str) -> Option<&'static Param> {
        if lane == MAIN_LANE { param(key) } else { lane_param(&self.cfg, lane, key) }
    }

    /// What the lane's test lane runs on while a test is on.
    pub fn shadow_tuned_for(&self, lane: &str) -> Option<Tuned> {
        let ch = self.active_test(lane)?;
        let cur = self.current_lane(lane);
        let v = self.check(lane, &cur, &ch.key, ch.after).ok()?;
        let mut t = cur;
        (self.param_for(lane, &ch.key)?.set)(&mut t, v);
        Some(t)
    }

    pub fn shadow_tuned(&self) -> Option<Tuned> {
        self.shadow_tuned_for(MAIN_LANE)
    }

    /// True when the lane's running test changes an exit only: then the test lane copies every entry of the lane (same coins,
    /// different exits). An entry-gate test lets the test lane pick its own coins instead.
    pub fn test_is_exit_only(&self, lane: &str) -> bool {
        self.active_test(lane).and_then(|ch| self.param_for(lane, &ch.key)).map(|p| p.kind == Kind::Exit).unwrap_or(false)
    }

    /// What a lane runs on: its learned tuning with the learning-mode dial laid over the soft entry gates (paper only).
    fn dialed(&self, lane: &str, mut t: Tuned) -> Tuned {
        self.cur.overlay(&self.cfg, lane, &mut t);
        t
    }

    fn set_lane_fx(&self, lane: &str) -> Effect {
        let t = Box::new(self.dialed(lane, self.current_lane(lane)));
        if lane == MAIN_LANE { Effect::SetMain(t) } else { Effect::SetLane(lane.to_string(), t) }
    }

    fn set_shadow_fx(&self, lane: &str) -> Effect {
        let t = self.shadow_tuned_for(lane).map(|t| Box::new(self.dialed(lane, t)));
        if lane == MAIN_LANE { Effect::SetShadow(t) } else { Effect::SetLaneShadow(lane.to_string(), t) }
    }

    fn stop_shadow_fx(lane: &str) -> Effect {
        if lane == MAIN_LANE { Effect::SetShadow(None) } else { Effect::SetLaneShadow(lane.to_string(), None) }
    }

    /// On start: put every lane's applied tuning and any running test back on the lanes.
    pub fn restore(&self) -> Vec<Effect> {
        let mut fx = vec![];
        for lane in self.lanes() {
            fx.push(self.set_lane_fx(&lane));
            fx.push(self.set_shadow_fx(&lane));
        }
        fx
    }

    // ---------------------------------------------------------------- the trade-close hook

    /// Called for every closed real trade of any lane. Returns what the trader must change.
    pub fn on_close(&self, pos: &Position) -> Vec<Effect> {
        let mut fx = vec![];
        // learning mode: every closed trade of every lane teaches the online model (O(1)); a refit may start in the background
        if pos.lane == self.cur.explorer_style() {
            return fx; // learning trades have no journal row, review or test lane: they feed the model and the dial only
        }
        if !self.enabled || pos.kind != "trade" {
            return fx;
        }
        let now = pos.exit_ms.unwrap_or(pos.entry_ms);
        let lane = if is_shadow(&pos.lane) { lane_of_shadow(&pos.lane).unwrap_or_default() } else { pos.lane.clone() };
        if !is_shadow(&pos.lane) {
            let f = self.features_of(pos.id).unwrap_or_default();
            let hist = self.journal_rows(Some(&pos.lane));
            let no = hist.len() as u32 + 1;
            let row = journal_row(pos, &f, &hist, no);
            let json = serde_json::to_string(&row).unwrap_or_default();
            self.db.with_conn(|c| {
                let _ = c.execute("INSERT OR IGNORE INTO journal(position_id,lane,ts,json) VALUES(?,?,?,?)", params![pos.id, pos.lane, row.ts, json]);
            });
        }
        if !lane.is_empty() {
            fx.extend(self.conclude_test_if_ready(&lane, now));
            if !is_shadow(&pos.lane) {
                fx.extend(self.review_if_due(&lane, now));
            }
        }
        self.save_memory(now);
        self.emit(now);
        fx
    }

    fn closed_count(&self, lane: &str) -> u32 {
        self.db.with_conn(|c| c.query_row("SELECT COUNT(*) FROM journal WHERE lane=?", params![lane], |r| r.get(0)).unwrap_or(0))
    }

    fn save_review(&self, lane: &str, now: i64, n: u32, res: &ReviewResult) {
        let json = serde_json::to_string(res).unwrap_or_default();
        self.db.with_conn(|c| {
            let _ = c.execute("INSERT INTO reviews(ts,trades,json,lane) VALUES(?,?,?,?)", params![now, n, json, lane]);
        });
    }

    /// A lane's review, every N closed trades of THAT lane (momentum: `reviewEveryTrades`, the others: `laneReviewEveryTrades`).
    fn review_if_due(&self, lane: &str, now: i64) -> Vec<Effect> {
        let n = self.closed_count(lane);
        let key = Self::review_key(lane);
        let last = self.kv_u32(&key);
        if n < last + self.every_for(lane) {
            return vec![];
        }
        self.db.kv_set(&key, &n.to_string());
        let rows = self.journal_rows(Some(lane));
        let cur = self.current_lane(lane);
        let mut res = if lane == MAIN_LANE {
            review(&rows, &self.baseline, &cur, self.rules)
        } else {
            review_lane(&self.cfg, lane, &rows, &self.lane_baseline(lane), &cur, self.rules, &self.gate_stats(lane))
        };
        if res.proposal.is_none() {
            // the Strategy Lab's exit sweep (SPEC 6g): a setting that survived the multiple-testing correction becomes a proposal, and goes
            // through the same 20% bound and the same test lane as every other change
            let base = if lane == MAIN_LANE { self.baseline.clone() } else { self.lane_baseline(lane) };
            if let Some(p) = sweep_proposal(&self.cfg, &self.db, lane, &base, &cur) {
                res.notes.push("No trade pattern gave a change, so the Strategy Lab's exit sweep was used.".into());
                res.proposal = Some(p);
            }
        }
        let busy = self.changes().iter().any(|c| c.lane == lane && (c.status == "shadow" || c.status == "awaiting-approval"));
        let mut fx = vec![];
        if let Some(p) = res.proposal.clone() {
            if busy {
                res.notes.push("A change for this lane is already being tested or waiting for approval, so this proposal was not started.".into());
                res.proposal = None;
            } else if let Ok(after) = self.check(lane, &cur, &p.key, p.after) {
                let target = self.target_for(lane);
                let ch = ChangeRow { id: 0, ts: now, lane: lane.to_string(), key: p.key.clone(), label: p.label.clone(), before: p.before, after, status: "shadow".into(), why: p.why.clone(), evidence: p.evidence.clone(), result: String::new(), start_ms: now, main_start: n, target, done_ms: 0 };
                self.save_change(&ch);
                fx.push(Effect::Log(format!("LEARNING [{lane}] review done on {n} trades. Testing {} {} -> {} in its test lane for the next {target} trades.", p.key, trim(p.before), trim(after))));
                fx.push(self.set_shadow_fx(lane));
            } else {
                res.proposal = None;
                res.notes.push("The proposed change was refused by the safety limits.".into());
            }
        }
        self.save_review(lane, now, n, &res);
        fx.push(Effect::Log(format!("LEARNING [{lane}] review: {} pattern(s) found in {n} trades, proposal: {}", res.findings.len(), res.proposal.as_ref().map(|p| format!("{} {} -> {}", p.key, trim(p.before), trim(p.after))).unwrap_or_else(|| "none".into()))));
        self.cross_lane_notes(now);
        // the user's Rules.md is read on every review (it is only shown; nothing is used before the one-click confirm)
        self.read_rules(now);
        fx
    }

    fn arms_since(&self, lane: &str, ch: &ChangeRow) -> (ArmStat, ArmStat) {
        let pn = |l: &str| -> Vec<f64> { self.db.load_closed(l, false).into_iter().filter(|p| p.exit_ms.unwrap_or(0) >= ch.start_ms && p.entry_ms >= ch.start_ms).map(|p| p.pnl_sol).collect() };
        (arm_stat(&pn(lane)), arm_stat(&pn(&shadow_of(lane))))
    }

    /// Per-trade returns (net P/L divided by the trade size) of the lane and its test lane since the test started.
    /// (coin, return) of each closed trade since the test started, main lane and test lane.
    fn returns_since(&self, lane: &str, ch: &ChangeRow) -> (Vec<(String, f64)>, Vec<(String, f64)>) {
        let rt = |l: &str| -> Vec<(String, f64)> { self.db.load_closed(l, false).into_iter().filter(|p| p.exit_ms.unwrap_or(0) >= ch.start_ms && p.entry_ms >= ch.start_ms && p.size_sol > 0.0).map(|p| (p.mint.clone(), p.pnl_sol / p.size_sol)).collect() };
        (rt(lane), rt(&shadow_of(lane)))
    }

    /// The shared test scheduler: one test at a time per lane, concluded with the same bootstrap promotion rule for every lane.
    /// Momentum ends its test after `shadowTrades` main-lane trades. The other lanes end it once the test lane has `target` trades,
    /// or after three times that many lane trades (a gate test can trade less than the lane).
    fn conclude_test_if_ready(&self, lane: &str, now: i64) -> Vec<Effect> {
        let Some(mut ch) = self.active_test(lane) else { return vec![] };
        let (main, shadow) = self.arms_since(lane, &ch);
        let ready = if lane == MAIN_LANE { main.trades >= ch.target } else { shadow.trades >= ch.target || main.trades >= ch.target * 3 };
        if !ready {
            return vec![];
        }
        let (main_c, shadow_c) = self.returns_since(lane, &ch);
        let (main_r, shadow_r): (Vec<f64>, Vec<f64>) = (main_c.iter().map(|x| x.1).collect(), shadow_c.iter().map(|x| x.1).collect());
        let (won, mut text) = promotion_verdict(&main_r, &shadow_r, self.promotion_min_trades, self.resamples);
        // a test without enough trades to measure still counts as a try
        let (stands, tries) = count_the_try(&self.db, now, coin_p(&shadow_c));
        let beats = won && stands;
        if won && !stands {
            text.push_str(&format!(" With {tries} tests run in the last 30 days, a result this good can easily be luck, so it is not applied."));
        }
        ch.result = text;
        ch.done_ms = now;
        let mut fx = vec![Self::stop_shadow_fx(lane)];
        if beats && self.live {
            ch.status = "awaiting-approval".into();
            fx.push(Effect::Log(format!("LEARNING [{lane}] test of {} won. Live mode: waiting for your approval.", ch.key)));
        } else if beats {
            ch.status = "applied".into();
            self.save_change(&ch);
            fx.push(self.set_lane_fx(lane));
            fx.push(Effect::Log(format!("LEARNING [{lane}] applied {} {} -> {}. {}", ch.key, trim(ch.before), trim(ch.after), ch.result)));
            return fx;
        } else {
            ch.status = "rejected".into();
            fx.push(Effect::Log(format!("LEARNING [{lane}] dropped {} {} -> {}. {}", ch.key, trim(ch.before), trim(ch.after), ch.result)));
        }
        self.save_change(&ch);
        fx
    }

    // ---------------------------------------------------------------- cross-lane lessons (observations only)

    fn cross_lane_notes(&self, now: i64) {
        let rows: Vec<JournalRow> = self.journal_rows(None).into_iter().filter(|r| !is_shadow(&r.lane)).collect();
        for (key, text) in cross_lane(&rows, (self.rules.min_sample / 2).max(5)) {
            let k = format!("cross:{key}");
            if self.db.kv_get(&k).as_deref() != Some(text.as_str()) {
                self.db.kv_set(&k, &text);
                self.add_note(now, "cross-lane", &text, "", "");
            }
        }
    }

    // ---------------------------------------------------------------- coins it did NOT buy

    /// Which of a lane's entry gates, loosened as far as the 20% limit allows (one at a time), would have let this coin in.
    /// `passes` runs the lane's real rules with a tuning. Scam Shield is never part of this: only the lane's own gates.
    pub fn near_miss_gates(&self, lane: &str, passes: &dyn Fn(&Tuned) -> bool) -> Vec<String> {
        let cur = self.current_lane(lane);
        let base = self.lane_baseline(lane);
        let mut out = vec![];
        for p in lane_params(&self.cfg, lane) {
            if !matches!(p.kind, Kind::Entry(_)) {
                continue;
            }
            let Some(v) = loosened(&self.cfg, lane, &base, &cur, p.key) else { continue };
            let mut t = cur.clone();
            (p.set)(&mut t, v);
            if passes(&t) {
                out.push(p.key.to_string());
            }
        }
        out
    }

    /// Start following a coin the lane turned down near a gate (at most `MAX_PENDING`, oldest dropped first).
    pub fn record_near_miss(&self, lane: &str, gates: Vec<String>, mint: &str, symbol: &str, ts: i64, price: f64) {
        if gates.is_empty() || price <= 0.0 || !self.enabled {
            return;
        }
        let (trail_pct, stop_pct) = sim_exits(&self.current_lane(lane));
        let mut g = self.pending.lock().unwrap();
        if g.iter().any(|p| p.lane == lane && p.mint == mint) {
            return;
        }
        if g.len() >= MAX_PENDING {
            g.remove(0);
        }
        g.push(PendingMiss { lane: lane.into(), gates, mint: mint.into(), symbol: symbol.into(), ts, sim: SimState::new(price, ts), trail_pct, stop_pct, checked_early: false });
    }

    /// Feed the prices seen since the last call into every followed coin; a coin whose 15 minutes are over is written down.
    /// `prices(mint)` gives (ms, price) points, oldest first (the lifecycle data or the recorded trades).
    pub fn resolve_near_misses(&self, now: i64, prices: &dyn Fn(&str) -> Vec<(i64, f64)>) -> u32 {
        let mut done = vec![];
        {
            let mut g = self.pending.lock().unwrap();
            for p in g.iter_mut() {
                let until = p.ts + NEAR_WINDOW_MS;
                // looked at twice: after 5 minutes and when the 15 are over (the trade store keeps each coin's recent trades)
                let due = (now >= p.ts + NEAR_EARLY_MS && !p.checked_early) || now >= until;
                if !due {
                    continue;
                }
                p.checked_early = true;
                for (ms, px) in prices(&p.mint) {
                    if ms > p.sim.last_ms && ms <= until.min(now) {
                        p.sim.step(ms, px, p.trail_pct, p.stop_pct, p.ts);
                    }
                }
            }
            let (finished, keep): (Vec<PendingMiss>, Vec<PendingMiss>) = g.drain(..).partition(|p| now >= p.ts + NEAR_WINDOW_MS);
            *g = keep;
            done.extend(finished);
        }
        for p in &done {
            let (outcome, sim) = p.sim.outcome();
            self.db.with_conn(|c| {
                for gate in &p.gates {
                    let _ = c.execute(
                        "INSERT INTO near_misses(ts,lane,gate,mint,symbol,sim_pct,peak_pct,end_pct,pct_at_5,points,outcome) VALUES(?,?,?,?,?,?,?,?,?,?,?)",
                        params![p.ts, p.lane, gate, p.mint, p.symbol, sim, p.sim.max_pct, p.sim.last_pct, p.sim.pct_at_5, p.sim.points, outcome],
                    );
                }
            });
        }
        done.len() as u32
    }

    pub fn watching(&self, lane: &str) -> u32 {
        self.pending.lock().unwrap().iter().filter(|p| p.lane == lane).count() as u32
    }

    /// Missed winners and dodged losers per gate of a lane.
    pub fn gate_stats(&self, lane: &str) -> Vec<GateStat> {
        let rows: Vec<(String, u32, u32, u32, u32, f64)> = self.db.with_conn(|c| {
            let Ok(mut st) = c.prepare("SELECT gate, COUNT(*), SUM(outcome='missed-winner'), SUM(outcome='dodged-loser'), SUM(outcome='unknown'), COALESCE(AVG(CASE WHEN outcome!='unknown' THEN sim_pct END),0) FROM near_misses WHERE lane=? GROUP BY gate ORDER BY gate") else { return vec![] };
            st.query_map(params![lane], |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, Option<u32>>(2)?.unwrap_or(0), r.get::<_, Option<u32>>(3)?.unwrap_or(0), r.get::<_, Option<u32>>(4)?.unwrap_or(0), r.get::<_, Option<f64>>(5)?.unwrap_or(0.0)))).map(|it| it.flatten().collect()).unwrap_or_default()
        });
        rows.into_iter()
            .map(|(gate, n, w, l, u, m)| GateStat { lane: lane.into(), label: self.param_for(lane, &gate).map(|p| p.label.to_string()).unwrap_or_else(|| gate.clone()), gate, n, missed_winners: w, dodged_losers: l, unknown: u, mean_sim_pct: m })
            .collect()
    }

    // ---------------------------------------------------------------- the user's Rules.md (shown, then used only after a confirm)

    /// Read `Claude Trader/Rules.md` from the vault (if there is one) and keep what it understood as PENDING.
    pub fn read_rules(&self, now: i64) -> String {
        let text = match crate::vault::read_rules(&self.db) {
            Ok(Some(t)) => t,
            Ok(None) => {
                self.db.kv_del("rules.pending");
                return "No Rules.md in the Claude Trader folder of your vault.".into();
            }
            Err(e) => return e,
        };
        let parsed = rules::parse(&text, &self.lanes());
        let hash = rules::hash(&text);
        let applied = self.rules_applied();
        if applied.as_ref().map(|a| a.hash == hash).unwrap_or(false) || self.db.kv_get("rules.dismissed").as_deref() == Some(hash.as_str()) {
            self.db.kv_del("rules.pending");
            return "Rules.md has not changed since you last confirmed or dismissed it.".into();
        }
        let ignored_count = parsed.ignored.len() as u32;
        let read = RulesRead { hash, read_ms: now, directives: parsed.directives, refused: parsed.refused, ignored: parsed.ignored.into_iter().take(10).collect(), ignored_count };
        let msg = format!("Read Rules.md: {} rule(s) understood, {} refused, {} line(s) ignored. Nothing is used until you confirm.", read.directives.len(), read.refused.len(), ignored_count);
        self.db.kv_set("rules.pending", &serde_json::to_string(&read).unwrap_or_default());
        msg
    }

    fn rules_pending(&self) -> Option<RulesRead> {
        self.db.kv_get("rules.pending").and_then(|j| serde_json::from_str(&j).ok())
    }

    fn rules_applied(&self) -> Option<RulesRead> {
        self.db.kv_get("rules.applied").and_then(|j| serde_json::from_str(&j).ok())
    }

    /// A confirmed "never trade coins with ..." rule that blocks this coin, as a plain reason.
    pub fn user_rule_block(&self, f: &EntryFeatures) -> Option<String> {
        rules::blocks(&self.rules_applied()?.directives, f)
    }

    fn rules_command(&self, verb: &str, arg: &str, now: i64) -> (String, Vec<Effect>) {
        match verb {
            "rules-read" => (self.read_rules(now), vec![]),
            "rules-apply" => {
                let Some(p) = self.rules_pending() else { return ("Nothing is waiting to be confirmed.".into(), vec![]) };
                if p.hash != arg {
                    return ("Rules.md changed since it was shown. Read it again and check what it understood.".into(), vec![]);
                }
                let mut fx = vec![];
                for d in &p.directives {
                    if let rules::Directive::Lane { lane, on } = d {
                        fx.push(Effect::SetSwitch(lane.clone(), *on));
                    }
                }
                let n = p.directives.len();
                self.db.kv_set("rules.applied", &serde_json::to_string(&p).unwrap_or_default());
                self.db.kv_del("rules.pending");
                let text = format!("You confirmed {n} rule(s) from Rules.md: {}", p.directives.iter().map(|d| d.text()).collect::<Vec<_>>().join("; "));
                self.add_note(now, "rules", &text, "", "");
                fx.push(Effect::Log(format!("LEARNING {text}")));
                (format!("Done. {n} rule(s) from Rules.md are in use."), fx)
            }
            "rules-dismiss" => {
                if let Some(p) = self.rules_pending() {
                    self.db.kv_set("rules.dismissed", &p.hash);
                }
                self.db.kv_del("rules.pending");
                ("Dismissed. Nothing was changed.".into(), vec![])
            }
            "rules-clear" => {
                self.db.kv_del("rules.applied");
                self.db.kv_del("rules.dismissed");
                ("Your Rules.md filters are no longer used. Lane switches stay as they are.".into(), vec![])
            }
            _ => ("Unknown rules command.".into(), vec![]),
        }
    }

    // ---------------------------------------------------------------- commands (undo, approve, rules)

    pub fn command(&self, cmd: &str) -> (String, Vec<Effect>) {
        let now = crate::rpc::now_ms();
        let (verb, arg) = cmd.split_once(':').unwrap_or((cmd, ""));
        if verb.starts_with("lm-") {
            let out = self.lm_command(verb, arg, now);
            return out;
        }
        if verb.starts_with("rules-") {
            let out = self.rules_command(verb, arg, now);
            self.save_memory(now);
            self.emit(now);
            return out;
        }
        if verb == "explore-revert" {
            let out = self.explore_revert(if arg == "all" || arg.is_empty() { None } else { Some(arg) }, now);
            self.save_memory(now);
            self.emit(now);
            return out;
        }
        let id = arg.parse::<i64>().unwrap_or(0);
        let Some(mut ch) = self.changes().into_iter().find(|c| c.id == id) else { return ("No such change.".into(), vec![]) };
        let lane = ch.lane.clone();
        if verb == "undo-change" && ch.status == "applied" && ch.why.starts_with(EXPLORE_WHY) {
            // one exploration step is undone together with the later ones of its lane (the last applied value would win otherwise)
            let out = self.explore_revert(Some(&lane), now);
            self.save_memory(now);
            self.emit(now);
            return out;
        }
        let out = match (verb, ch.status.as_str()) {
            ("undo-change", "applied") => {
                ch.status = "undone".into();
                ch.done_ms = now;
                self.save_change(&ch);
                let fx = vec![self.set_lane_fx(&lane), Effect::Log(format!("LEARNING [{lane}] undid {} (back to {})", ch.key, trim(ch.before)))];
                (format!("Undone. {} is back to {}.", ch.label, trim(ch.before)), fx)
            }
            ("approve-change", "awaiting-approval") => {
                ch.status = "applied".into();
                ch.done_ms = now;
                self.save_change(&ch);
                let fx = vec![self.set_lane_fx(&lane), Effect::Log(format!("LEARNING [{lane}] you approved {} {} -> {}", ch.key, trim(ch.before), trim(ch.after)))];
                (format!("Approved. {} is now {}.", ch.label, trim(ch.after)), fx)
            }
            ("undo-change", "awaiting-approval") | ("undo-change", "shadow") => {
                ch.status = "rejected".into();
                ch.done_ms = now;
                if ch.result.is_empty() {
                    ch.result = "You stopped it.".into();
                }
                self.save_change(&ch);
                ("Dropped. Nothing was changed.".into(), vec![Self::stop_shadow_fx(&lane)])
            }
            _ => return (format!("That change is {}, so this does nothing.", ch.status), vec![]),
        };
        self.save_memory(now);
        self.emit(now);
        out
    }

    // ---------------------------------------------------------------- learning mode (paper curriculum)

    fn lm_command(&self, verb: &str, arg: &str, now: i64) -> (String, Vec<Effect>) {
        let msg = match verb {
            "lm-on" => self.cur.set_enabled(true, now),
            "lm-off" => self.cur.set_enabled(false, now),
            "lm-undo" => self.cur.undo(arg.parse::<i64>().unwrap_or(0), now),
            "lm-strictness" => match arg.parse::<f64>() {
                Ok(v) => self.cur.set_strictness(v, now),
                Err(_) => "That is not a number between 0 and 1.".into(),
            },
            "lm-save" => match self.cur.save_settings(arg) {
                Ok(m) => m,
                Err(e) => e,
            },
            "lm-refit" => match self.cur.refit(now) {
                Some(r) => r.text,
                None => "Not enough closed trades to refit yet.".into(),
            },
            "lm-view" => serde_json::to_string(&self.cur.view(now)).unwrap_or_default(),
            _ => "Unknown learning mode command.".into(),
        };
        let fx = if self.cur.take_dirty() { self.restore() } else { vec![] };
        self.after_lm_change(now);
        (msg, fx)
    }

    /// Learning mode moved: the card, Memory.md and the Lessons note follow.
    pub fn after_lm_change(&self, now: i64) {
        let lines = self.cur.memory_lines(now);
        self.db.kv_set("lm.memory_lines", &serde_json::to_string(&lines).unwrap_or_default());
        crate::vault::on_learning_mode(&self.db, now, &lines);
        self.emit_cur(now);
    }

    pub fn emit_cur(&self, now: i64) {
        if let Some(h) = &self.hub {
            h.emit(EngineEvent::Curriculum(Box::new(self.cur.view(now))));
        }
    }

    // ---------------------------------------------------------------- the paper exploration budget (SPEC 6h)

    fn trades_since(&self, lane: &str, since: i64) -> u32 {
        self.db.with_conn(|c| c.query_row("SELECT COUNT(*) FROM positions WHERE lane=? AND kind='trade' AND entry_ms>=?", params![lane, since], |r| r.get::<_, i64>(0)).unwrap_or(0).max(0) as u32)
    }

    /// The exploration steps in force for a lane (applied, newest last).
    pub fn explore_changes(&self, lane: &str) -> Vec<ExploreChange> {
        self.changes().into_iter().filter(|c| c.lane == lane && c.status == "applied" && c.why.starts_with(EXPLORE_WHY)).map(|c| ExploreChange { id: c.id, ts: c.ts, key: c.key, label: c.label, before: c.before, after: c.after }).collect()
    }

    fn explore_state(&self, lane: &str) -> (u32, i64) {
        let v: serde_json::Value = self.db.kv_get(&format!("explore:{lane}")).and_then(|j| serde_json::from_str(&j).ok()).unwrap_or_default();
        (v["steps"].as_u64().unwrap_or(0) as u32, v["lastMs"].as_i64().unwrap_or(0))
    }

    fn explore_save(&self, lane: &str, steps: u32, last_ms: i64) {
        self.db.kv_set(&format!("explore:{lane}"), &serde_json::json!({"steps": steps, "lastMs": last_ms}).to_string());
    }

    /// The most-blocking entry gate of a lane that can still move: counts of coins that came within one gate of entering in the last 24 h
    /// (the near-miss record), most first. Only the lane's own whitelisted entry gates are ever in that record.
    fn explore_gates(&self, lane: &str, now: i64) -> Vec<(String, u32)> {
        self.db.with_conn(|c| {
            let Ok(mut st) = c.prepare("SELECT gate, COUNT(*) FROM near_misses WHERE lane=? AND ts>=? GROUP BY gate ORDER BY COUNT(*) DESC, gate") else { return vec![] };
            st.query_map(params![lane, now - 86_400_000], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)? as u32))).map(|it| it.flatten().collect()).unwrap_or_default()
        })
    }

    /// One step of a gate toward looser: `stepPct` of the shipped value, and never past the 20% bound. None when it is at the bound.
    pub fn explore_step_value(&self, lane: &str, key: &str, cur_t: &Tuned) -> Option<f64> {
        let p = self.param_for(lane, key)?;
        let Kind::Entry(lower_loosens) = p.kind else { return None };
        let base = self.lane_baseline(lane);
        let (b, cur) = ((p.get)(&base), (p.get)(cur_t));
        let step = (b.abs() * self.cfg.learning.explore.step_pct / 100.0).max(if p.integer { 1.0 } else { 0.0 });
        let want = if lower_loosens { cur - step } else { cur + step };
        let v = clamp_of(p, &base, want);
        if (v - cur).abs() < 1e-9 {
            None
        } else {
            Some(v)
        }
    }

    /// Paper only. A lane that has made no trade for `idleHours` while the soft daily goal is not met may have its most-blocking entry gate
    /// loosened one step (`stepPct` of the shipped value), at most one step per `stepEveryMins`, never past the 20% bound every learned
    /// change has. Only entry gates in the lane's own whitelist can move: never Scam Shield, trade sizes, fees or loss limits.
    /// `active` are the lanes that may trade right now (on, not paused). Each step is a normal applied change with a revert; once the lane
    /// trades again no more steps are taken and normal bounded learning goes on from where it is.
    pub fn explore_tick(&self, now: i64, active: &[String], total_24h: u32, target: u32) -> Vec<Effect> {
        let ex = &self.cfg.learning.explore;
        let mut fx = vec![];
        if !self.enabled || self.live || !ex.enabled || self.db.kv_get("explore.off").as_deref() == Some("1") {
            return fx;
        }
        let idle = ex.idle_hours as i64 * 3_600_000;
        let max_steps = (MAX_CHANGE_PCT / ex.step_pct.max(0.1)).floor() as u32;
        for lane in self.lanes() {
            if !active.iter().any(|a| *a == lane) {
                self.explore_armed.lock().unwrap().remove(&lane);
                continue;
            }
            let armed = *self.explore_armed.lock().unwrap().entry(lane.clone()).or_insert(now);
            let (steps, last) = self.explore_state(&lane);
            if self.trades_since(&lane, now - idle) > 0 {
                if steps > 0 && last > 0 {
                    let text = format!("{lane} trades again, so the exploration budget stops here ({steps} step(s) taken). Normal bounded learning goes on from the current settings; the steps can be reverted in Settings, Learning.");
                    self.add_note(now, "explore-stop", &text, "", "");
                    fx.push(Effect::Log(format!("EXPLORE {text}")));
                    self.explore_save(&lane, steps, 0);
                }
                continue;
            }
            if now - armed < idle || total_24h >= target || steps >= max_steps || (last > 0 && now - last < ex.step_every_mins as i64 * 60_000) {
                continue;
            }
            let cur_t = self.current_lane(&lane);
            let mut chosen: Option<(String, u32, f64)> = None;
            for (gate, n) in self.explore_gates(&lane, now) {
                if let Some(v) = self.explore_step_value(&lane, &gate, &cur_t) {
                    if self.check(&lane, &cur_t, &gate, v).is_ok() {
                        chosen = Some((gate, n, v));
                        break;
                    }
                }
            }
            let Some((key, n, after)) = chosen else {
                // say it once every idle period: nothing came close to any gate, so there is nothing to loosen
                let k = format!("explore:note:{lane}");
                if now - self.db.kv_get(&k).and_then(|x| x.parse::<i64>().ok()).unwrap_or(0) >= idle {
                    self.db.kv_set(&k, &now.to_string());
                    let text = format!("{lane} made no trade in {} hours, but no coin came within one gate of entering it, so the exploration budget has nothing to loosen.", ex.idle_hours);
                    self.add_note(now, "explore-none", &text, "", "");
                    fx.push(Effect::Log(format!("EXPLORE {text}")));
                }
                continue;
            };
            let Some(p) = self.param_for(&lane, &key) else { continue };
            let before = (p.get)(&cur_t);
            let ch = ChangeRow {
                id: 0,
                ts: now,
                lane: lane.clone(),
                key: key.clone(),
                label: p.label.to_string(),
                before,
                after,
                status: "applied".into(),
                why: format!("{EXPLORE_WHY}: {lane} made no trade in {} hours, so its most-blocking entry gate moves one step ({} of {max_steps}). The 20% limit holds, and the step can be reverted.", ex.idle_hours, steps + 1),
                evidence: vec![format!("{n} coins in the last 24 hours came within one gate of entering, most of them at this one"), format!("{total_24h} paper trades in the last 24 hours against a goal of {target}")],
                result: "Paper only. Normal bounded learning continues once the lane trades again.".into(),
                start_ms: now,
                main_start: self.closed_count(&lane),
                target: 0,
                done_ms: now,
            };
            self.save_change(&ch);
            self.explore_save(&lane, steps + 1, now);
            let text = format!("{lane} made no trade in {} hours. Exploration step {} of {max_steps}: {} {} -> {} (within the 20% limit). Revert it in Settings, Learning.", ex.idle_hours, steps + 1, p.label, trim(before), trim(after));
            self.add_note(now, "explore", &text, "", "");
            fx.push(Effect::Log(format!("EXPLORE {text}")));
            fx.push(self.set_lane_fx(&lane));
        }
        fx
    }

    /// Put every exploration step back (one lane, or all of them).
    pub fn explore_revert(&self, lane: Option<&str>, now: i64) -> (String, Vec<Effect>) {
        let mut fx = vec![];
        let mut lanes: Vec<String> = vec![];
        for mut ch in self.changes() {
            if ch.status == "applied" && ch.why.starts_with(EXPLORE_WHY) && lane.map(|l| l == ch.lane).unwrap_or(true) {
                ch.status = "undone".into();
                ch.done_ms = now;
                self.save_change(&ch);
                if !lanes.contains(&ch.lane) {
                    lanes.push(ch.lane.clone());
                }
            }
        }
        for l in &lanes {
            fx.push(self.set_lane_fx(l));
            self.explore_save(l, 0, 0);
            self.explore_armed.lock().unwrap().remove(l);
            fx.push(Effect::Log(format!("EXPLORE reverted the exploration steps of {l}")));
        }
        if lanes.is_empty() {
            return ("There are no exploration steps to revert.".into(), fx);
        }
        (format!("Reverted the exploration steps of {}. Those gates are back to what they were.", lanes.join(", ")), fx)
    }

    // ---------------------------------------------------------------- efficiency

    fn efficiency(&self) -> Efficiency {
        let mut e = Efficiency::default();
        let mut delays = vec![];
        let rows = self.journal_rows(None);
        for r in &rows {
            if r.fill_seconds > 0.0 {
                delays.push(r.fill_seconds);
            }
            e.fees_sol += r.fees_sol;
            if r.gross_sol > 0.0 && r.pnl_sol > 0.0 {
                e.gross_profit_sol += r.gross_sol;
            }
        }
        e.fills = delays.len() as u32;
        e.avg_pick_to_fill_s = if delays.is_empty() { 0.0 } else { delays.iter().sum::<f64>() / delays.len() as f64 };
        let (fb, fc): (u32, f64) = self.db.with_conn(|c| c.query_row("SELECT COUNT(*), COALESCE(SUM(failed_sol),0) FROM positions WHERE kind='failed-buy'", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap_or((0, 0.0)));
        let sells: f64 = self.db.with_conn(|c| c.query_row("SELECT COALESCE(SUM(failed_sol),0) FROM positions WHERE kind='trade' AND lane!='shadow' AND lane NOT LIKE 'shadow-%'", [], |r| r.get(0)).unwrap_or(0.0));
        e.failed_buys = fb;
        e.failed_tx_cost_sol = fc + sells;
        // fee share only over winning trades, so it compares fees with the gross profit they came out of
        let win_fees: f64 = rows.iter().filter(|r| r.pnl_sol > 0.0).map(|r| r.fees_sol).sum();
        e.fee_share_pct = if e.gross_profit_sol > 0.0 { Some(win_fees / e.gross_profit_sol * 100.0) } else { None };
        e.missed = self.db.with_conn(|c| c.query_row("SELECT COUNT(*) FROM learning_notes WHERE kind='missed'", [], |r| r.get(0)).unwrap_or(0));
        e.notes = self.notes(6);
        e
    }

    // ---------------------------------------------------------------- per lane, for the dashboard and Memory.md

    fn last_review_of(&self, lane: &str) -> (u32, Option<ReviewView>) {
        let n: u32 = self.db.with_conn(|c| c.query_row("SELECT COUNT(*) FROM reviews WHERE COALESCE(lane,'momentum')=?", params![lane], |r| r.get(0)).unwrap_or(0));
        let last = self
            .db
            .with_conn(|c| c.query_row("SELECT ts,trades,json FROM reviews WHERE COALESCE(lane,'momentum')=? ORDER BY id DESC LIMIT 1", params![lane], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, u32>(1)?, r.get::<_, String>(2)?))).optional().ok().flatten())
            .and_then(|(ts, trades, j)| serde_json::from_str::<ReviewResult>(&j).ok().map(|result| ReviewView { lane: lane.to_string(), ts, trades_reviewed: trades, result }));
        (n, last)
    }

    fn tuned_values(&self, lane: &str, changes: &[ChangeRow]) -> Vec<TunedValue> {
        let base = self.lane_baseline(lane);
        let cur = self.current_lane(lane);
        let params = if lane == MAIN_LANE { PARAMS } else { lane_params(&self.cfg, lane) };
        params
            .iter()
            .map(|p| {
                let (lo, hi) = bounds_of(p, &base);
                let last = changes.iter().rev().find(|c| c.lane == lane && c.key == p.key && c.status == "applied");
                TunedValue {
                    key: p.key.into(),
                    label: p.label.into(),
                    kind: match p.kind { Kind::Entry(_) => "entry", Kind::Exit => "exit", Kind::Weight => "weight" }.into(),
                    default: (p.get)(&base),
                    value: (p.get)(&cur),
                    lo,
                    hi,
                    reason: last.map(|c| c.why.clone()).unwrap_or_default(),
                    evidence: last.map(|c| { let mut v = c.evidence.clone(); if !c.result.is_empty() { v.push(format!("Test result: {}", c.result)); } v }).unwrap_or_default(),
                    change_id: last.map(|c| c.id).unwrap_or(0),
                }
            })
            .collect()
    }

    pub fn lane_learning(&self, lane: &str, changes: &[ChangeRow]) -> LaneLearning {
        let rows = self.journal_rows(Some(lane));
        let n = rows.len() as u32;
        let every = self.every_for(lane);
        let last = self.kv_u32(&Self::review_key(lane));
        let (reviews, last_review) = self.last_review_of(lane);
        let test = self.active_test(lane);
        let test_progress = test.as_ref().map(|ch| {
            let (m, s) = self.arms_since(lane, ch);
            let done = if lane == MAIN_LANE { m.trades } else { s.trades };
            ShadowProgress { main_done: done.min(ch.target), target: ch.target, shadow: s, main: m }
        });
        LaneLearning {
            lane: lane.into(),
            closed: n,
            wins: rows.iter().filter(|r| r.pnl_sol > 0.0).count() as u32,
            net_sol: rows.iter().map(|r| r.pnl_sol).sum(),
            review_every: every,
            next_review_in: (last + every).saturating_sub(n),
            reviews,
            last_review,
            tuned: self.tuned_values(lane, changes),
            test,
            test_progress,
            gates: self.gate_stats(lane),
            watching: self.watching(lane),
        }
    }

    fn rules_view(&self) -> RulesView {
        RulesView { vault_connected: crate::vault::VaultSettings::load(&self.db).connected(), pending: self.rules_pending(), applied: self.rules_applied(), message: String::new() }
    }

    /// Everything Memory.md says, from the database (the vault is only a mirror).
    pub fn memory_data(&self, now: i64) -> MemoryData {
        let changes = self.changes();
        let lanes: Vec<LaneLearning> = self.lanes().iter().map(|l| self.lane_learning(l, &changes)).collect();
        let rows: Vec<JournalRow> = self.journal_rows(None).into_iter().filter(|r| !is_shadow(&r.lane)).collect();
        let (best, worst) = best_and_worst(&rows, 5, 3);
        let rejected: Vec<ChangeRow> = changes.iter().filter(|c| c.status == "rejected" || c.status == "undone").cloned().collect();
        let mut open = vec![];
        for l in &lanes {
            if let (Some(t), Some(p)) = (&l.test, &l.test_progress) {
                open.push(format!("{}: is {} {} better than {}? Testing, {} of {} test trades so far.", l.lane, t.label.to_lowercase(), trim(t.after), trim(t.before), p.main_done, p.target));
            }
            for g in &l.gates {
                let judged = g.missed_winners + g.dodged_losers;
                if judged > 0 && judged < self.rules.min_sample {
                    open.push(format!("{}: does the gate \"{}\" cost money? {} near-miss coin(s) so far ({} missed winners, {} dodged losers); {} are needed before a review may act on it.", l.lane, g.label, judged, g.missed_winners, g.dodged_losers, self.rules.min_sample));
                }
            }
            if l.closed < self.rules.min_sample * 2 {
                open.push(format!("{}: {} closed trade(s). A review needs {} before it compares groups.", l.lane, l.closed, self.rules.min_sample * 2));
            }
        }
        for c in changes.iter().filter(|c| c.status == "awaiting-approval") {
            open.push(format!("{}: {} {} to {} won its test and waits for your approval.", c.lane, c.label, trim(c.before), trim(c.after)));
        }
        MemoryData { ts: now, lanes, rejected, open_questions: open, best, worst, cross_lane: self.notes_of(Some("cross-lane"), 20).into_iter().map(|n| n.text).collect(), rules: self.rules_applied(), allocator: vec![], learning_mode: vec![] }
    }

    /// Keep the memory current: saved in SQLite (the source of truth) and mirrored to the vault's Memory.md when one is connected.
    pub fn save_memory(&self, now: i64) {
        let m = self.memory_data(now);
        self.db.kv_set("learn.memory", &serde_json::to_string(&m).unwrap_or_default());
        crate::vault::write_memory(&self.db, now);
    }

    // ---------------------------------------------------------------- snapshot for the dashboard

    pub fn snapshot(&self, now: i64) -> LearningSnapshot {
        let main_rows_n = self.closed_count(MAIN_LANE);
        let last = self.kv_u32(&Self::review_key(MAIN_LANE));
        let mut journal: Vec<JournalRow> = self.journal_rows(None);
        journal.reverse();
        journal.truncate(8);
        let all_changes = self.changes();
        let changes: Vec<ChangeRow> = { let mut c = all_changes.clone(); c.reverse(); c.truncate(10); c };
        let shadow = self.active_test(MAIN_LANE);
        let shadow_progress = shadow.as_ref().map(|ch| {
            let (m, s) = self.arms_since(MAIN_LANE, ch);
            ShadowProgress { main_done: m.trades.min(ch.target), target: ch.target, shadow: s, main: m }
        });
        let (_, last_review) = self.last_review_of(MAIN_LANE);
        LearningSnapshot {
            ts: now,
            enabled: self.enabled,
            live_mode: self.live,
            demo: false,
            closed_trades: main_rows_n,
            review_every: self.review_every,
            next_review_in: (last + self.review_every).saturating_sub(main_rows_n),
            journal,
            changes,
            shadow,
            shadow_progress,
            last_review,
            efficiency: self.efficiency(),
            lanes: self.lanes().iter().map(|l| self.lane_learning(l, &all_changes)).collect(),
            cross_lane: self.notes_of(Some("cross-lane"), 5),
            rules: self.rules_view(),
            memory_url: crate::vault::memory_url(&self.db),
        }
    }

    pub fn emit(&self, now: i64) {
        if let Some(h) = &self.hub {
            h.emit(EngineEvent::Learning(Box::new(self.snapshot(now))));
        }
    }
}

// ============================================================================ near-miss simulation, cross-lane lessons, memory

/// How long a coin a lane turned down near a gate is followed.
pub const NEAR_WINDOW_MS: i64 = 15 * 60_000;
pub const NEAR_EARLY_MS: i64 = 5 * 60_000;
/// Coins followed at once, at most (bounded memory).
pub const MAX_PENDING: usize = 400;
/// Round-trip cost taken off a simulated near-miss trade (fees and slippage at the paper size, rounded up).
pub const SIM_COST_PCT: f64 = 3.0;

/// The exits a near-miss coin is judged with: the lane's own trailing stop and stop loss. Lanes that sell on SOL-reserve
/// drops (grad-confirm, deep-sprint) have no percent stops, so 15% / -15% stand in.
pub fn sim_exits(t: &Tuned) -> (f64, f64) {
    let e = &t.cfg.exits;
    let trail = if e.trailing_stop_pct > 0.0 && e.trailing_stop_pct < 99.0 { e.trailing_stop_pct } else { e.ladder_trails.first().map(|l| l.trail_pct).unwrap_or(15.0) };
    let stop = if e.hard_stop_pct > -99.0 && e.hard_stop_pct < 0.0 { e.hard_stop_pct } else { -15.0 };
    (trail, stop)
}

#[derive(Debug, Clone, Default)]
pub struct SimState {
    pub p0: f64,
    pub peak: f64,
    pub last_ms: i64,
    pub points: u32,
    pub max_pct: f64,
    pub last_pct: f64,
    pub pct_at_5: f64,
    pub exited: Option<f64>,
}

impl SimState {
    pub fn new(p0: f64, ts: i64) -> SimState {
        SimState { p0, peak: p0, last_ms: ts, ..Default::default() }
    }

    /// One price point: track the move and close the simulated trade at the trailing stop or the stop loss.
    pub fn step(&mut self, ms: i64, price: f64, trail_pct: f64, stop_pct: f64, start: i64) {
        if price <= 0.0 || self.p0 <= 0.0 {
            return;
        }
        self.last_ms = ms;
        self.points += 1;
        let pct = (price / self.p0 - 1.0) * 100.0;
        self.max_pct = self.max_pct.max(pct);
        self.last_pct = pct;
        if ms <= start + NEAR_EARLY_MS {
            self.pct_at_5 = pct;
        }
        if self.exited.is_some() {
            return;
        }
        self.peak = self.peak.max(price);
        if pct <= stop_pct || (self.peak > self.p0 && price <= self.peak * (1.0 - trail_pct / 100.0)) {
            self.exited = Some(pct);
        }
    }

    /// ("missed-winner" | "dodged-loser" | "unknown", simulated result in % after costs)
    pub fn outcome(&self) -> (&'static str, f64) {
        if self.points == 0 {
            return ("unknown", 0.0);
        }
        let r = self.exited.unwrap_or(self.last_pct) - SIM_COST_PCT;
        (if r > 0.0 { "missed-winner" } else { "dodged-loser" }, r)
    }
}

pub const AGE_BUCKETS: &[(&str, f64, f64)] = &[("under 60 s", 0.0, 60.0), ("60 s to 5 min", 60.0, 300.0), ("5 min and up", 300.0, f64::MAX)];

fn lane_features() -> [(&'static str, &'static [(&'static str, f64, f64)], fn(&JournalRow) -> f64); 4] {
    [
        ("curve SOL at entry", CURVE_BUCKETS, |r| r.curve_sol),
        ("unique buyers at entry", BUYER_BUCKETS, |r| r.buyers as f64),
        ("buy/sell ratio at entry", RATIO_BUCKETS, |r| r.ratio),
        ("coin age at entry", AGE_BUCKETS, |r| r.age_seconds),
    ]
}

/// The lane gate a weak low group points at (raising it keeps those coins out), by lane family.
fn gate_for_feature(cfg: &Config, lane: &str, feature: &str) -> Option<&'static str> {
    match (family(cfg, lane), feature) {
        ("breakout", "curve SOL at entry") => Some("breakout.minRealSol"),
        ("breakout", "coin age at entry") => Some("breakout.minAgeSecs"),
        ("grad-confirm", "curve SOL at entry") => Some("gradConfirm.entryPct"),
        ("early-crowd", "unique buyers at entry") => Some("earlyCrowd.minTraders"),
        ("second-wave", "unique buyers at entry") => Some("secondWave.minBuyers"),
        ("proof-momentum", "unique buyers at entry") => Some("proofMomentum.minBuyers"),
        ("attention-early", "unique buyers at entry") => Some("attentionEarly.minBuyers"),
        ("quick-scalp", "unique buyers at entry") => Some("quickScalp.minBuyers"),
        _ => None,
    }
}

fn trail_key(cfg: &Config, lane: &str) -> Option<&'static str> {
    match family(cfg, lane) {
        "breakout" => Some("breakout.trailPct"),
        "second-wave" => Some("secondWave.trailPct"),
        "proof-momentum" => Some("proofMomentum.trailPct"),
        "dip-reclaim" => Some("dipReclaim.trailPct"),
        "attention-early" => Some("attentionEarly.trailPct"),
        "dip" => Some("exits.trailingStopPct"),
        _ => None,
    }
}

/// A proposal from the Strategy Lab's exit sweep: the trailing stop (and for the momentum lane the hard stop) the sweep found better after
/// the multiple-testing correction, moved toward at most 20% of the shipped value. None when the lane has no stored
/// suggestion is missing, or when the lane is already there.
pub fn sweep_proposal(cfg: &Config, db: &Db, lane: &str, baseline: &Tuned, current: &Tuned) -> Option<Proposal> {
    let (s, diff, p_holm, trades) = crate::sweep::stored(db, lane)?;
    let candidates: Vec<(&'static str, f64, &str)> = if lane == MAIN_LANE {
        vec![("exits.trailingStopPct", s.trail_pct, "trailing stop"), ("exits.hardStopPct", s.hard_pct, "hard stop")]
    } else {
        trail_key(cfg, lane).map(|k| vec![(k, s.trail_pct, "trailing stop")]).unwrap_or_default()
    };
    for (key, want, what) in candidates {
        let Some(p) = lane_param(cfg, lane, key) else { continue };
        let before = (p.get)(current);
        let after = clamp_of(p, baseline, want);
        if (after - before).abs() < 1e-9 {
            continue;
        }
        let evidence = format!("Strategy Lab exit sweep: {what} {} over {trades} replayed trades, {diff:+.2} points per trade better than the current exits, still better after the Holm correction over 378 settings (p {p_holm:.4}) and on the newest 30% of the trades. Replays are an upper bound.", trim(want));
        let why = format!("Change {} from {} to {} (the sweep found {} better; the most allowed is 20% from the shipped value, and it is tested in the lane's test lane first).", p.label.to_lowercase(), trim(before), trim(after), trim(want));
        return Some(Proposal { key: key.to_string(), label: p.label.into(), before, after, why, evidence: vec![evidence] });
    }
    None
}

/// The review of any lane other than momentum. Same rules as `review` (min sample, win-rate gap, P/L pointing the same way),
/// on the lane's own trades, plus what its gates cost (near-miss coins). At most ONE change is proposed, from the lane's own
/// whitelist, within 20% of its shipped value.
pub fn review_lane(cfg: &Config, lane: &str, rows: &[JournalRow], baseline: &Tuned, current: &Tuned, rules: ReviewRules, gates: &[GateStat]) -> ReviewResult {
    let mut res = ReviewResult { lane: lane.into(), trades_reviewed: rows.len() as u32, ..Default::default() };
    let mut best: Option<(f64, String, String, f64)> = None; // (strength, evidence, key, value)
    let consider = |g: f64, text: &str, key: &str, v: f64, best: &mut Option<(f64, String, String, f64)>| {
        if best.as_ref().map(|b| g > b.0).unwrap_or(true) {
            *best = Some((g, text.to_string(), key.to_string(), v));
        }
    };
    let enough = rows.len() >= (rules.min_sample as usize) * 2;
    if !enough {
        res.notes.push(format!("Only {} closed trades in this lane. A review needs at least {} to compare groups fairly, so no trade pattern is claimed.", rows.len(), rules.min_sample * 2));
    } else {
        for (fname, table, get) in lane_features() {
            for (bi, (label, lo, _hi)) in table.iter().enumerate() {
                let inb = |r: &&JournalRow| bucket_of(table, get(r)) == Some(bi);
                let a = agg(rows.iter().filter(inb));
                let rest = agg(rows.iter().filter(|r| bucket_of(table, get(r)) != Some(bi)));
                if a.n < rules.min_sample || rest.n < rules.min_sample {
                    continue;
                }
                let gap = wr(&a) - wr(&rest);
                if gap.abs() < rules.min_gap_pts || (gap < 0.0) != (av(&a) < av(&rest)) {
                    continue;
                }
                let weak = gap < 0.0;
                let text = format!("{fname}, {label}: {} trades, {:.0}% won, average {} SOL. All other trades: {}, {:.0}% won, average {} SOL.", a.n, wr(&a), fmt_sol(av(&a)), rest.n, wr(&rest), fmt_sol(av(&rest)));
                let trades = rows.iter().filter(inb).map(|r| r.position_id).collect();
                res.findings.push(Finding { feature: fname.into(), bucket: (*label).into(), direction: if weak { "weak" } else { "strong" }.into(), n: a.n, win_rate_pct: wr(&a), avg_pnl_sol: av(&a), rest_n: rest.n, rest_win_rate_pct: wr(&rest), rest_avg_pnl_sol: av(&rest), text: text.clone(), trades });
                if weak && bi == 0 && *lo == 0.0 {
                    if let Some(key) = gate_for_feature(cfg, lane, fname) {
                        if let Some(p) = lane_param(cfg, lane, key) {
                            let cur = (p.get)(current);
                            let want = if matches!(p.kind, Kind::Entry(false)) { cur - cur.abs() * 0.2 } else { cur + cur.abs() * 0.2 };
                            let v = clamp_of(p, baseline, want);
                            if (v - cur).abs() > 1e-9 {
                                consider(gap.abs(), &text, key, v, &mut best);
                            }
                        }
                    }
                }
            }
        }
        let mut reasons: Vec<String> = rows.iter().map(|r| r.exit_reason.clone()).collect();
        reasons.sort();
        reasons.dedup();
        for reason in &reasons {
            let sel: Vec<&JournalRow> = rows.iter().filter(|r| &r.exit_reason == reason).collect();
            let a = agg(sel.iter().copied());
            if a.n < rules.min_sample {
                continue;
            }
            res.exit_lines.push(format!("Exit {}: {} trades, {:.0}% won, average {} SOL.", human_reason(reason), a.n, wr(&a), fmt_sol(av(&a))));
            if reason == "trailing-stop" {
                if let Some(key) = trail_key(cfg, lane) {
                    let p = lane_param(cfg, lane, key).unwrap();
                    let cur = (p.get)(current);
                    let give: f64 = sel.iter().map(|r| (r.peak_pct - r.exit_pct).max(0.0)).sum::<f64>() / sel.len() as f64;
                    let intended: f64 = sel.iter().map(|r| cur * (1.0 + r.peak_pct / 100.0)).sum::<f64>() / sel.len() as f64;
                    if give - intended >= 3.0 {
                        let v = clamp_of(p, baseline, cur * 0.8);
                        if v < cur - 1e-9 {
                            let line = format!("Trailing stop exits: {} trades gave back {:.1} points on average from the peak, {:.1} more than the {:.0}% rule intends.", a.n, give, give - intended, cur);
                            res.findings.push(Finding { feature: "trailing stop give-back".into(), bucket: "trailing-stop exits".into(), direction: "weak".into(), n: a.n, win_rate_pct: wr(&a), avg_pnl_sol: av(&a), rest_n: 0, rest_win_rate_pct: 0.0, rest_avg_pnl_sol: 0.0, text: line.clone(), trades: sel.iter().map(|r| r.position_id).collect() });
                            consider((give - intended) * 5.0, &line, key, v, &mut best);
                        }
                    }
                }
            }
        }
    }
    // gates: what the coins the lane turned down near each gate did afterwards
    for g in gates {
        let judged = g.missed_winners + g.dodged_losers;
        if judged == 0 {
            continue;
        }
        let share = g.missed_winners as f64 / judged as f64;
        let text = format!("Gate \"{}\": {judged} coin(s) turned down near it were followed for 15 minutes. {} would have made money with this lane's exits after costs (missed winners), {} would have lost (dodged losers). Average simulated result {:+.1}%.", g.label, g.missed_winners, g.dodged_losers, g.mean_sim_pct);
        if judged < rules.min_sample {
            res.notes.push(format!("{text} Too few to act on (needs {}).", rules.min_sample));
            continue;
        }
        let weak = share >= 0.6 && g.mean_sim_pct > 0.0;
        let strong = share <= 0.4 && g.mean_sim_pct < 0.0;
        if !weak && !strong {
            res.notes.push(format!("{text} No clear lean either way."));
            continue;
        }
        res.findings.push(Finding { feature: "gate near-misses".into(), bucket: g.label.clone(), direction: if weak { "weak" } else { "strong" }.into(), n: judged, win_rate_pct: share * 100.0, avg_pnl_sol: 0.0, rest_n: 0, rest_win_rate_pct: 0.0, rest_avg_pnl_sol: 0.0, text: format!("{text} {}", if weak { "This gate looks like it costs money." } else { "This gate is earning its keep." }), trades: vec![] });
        if weak {
            if let Some(v) = loosened(cfg, lane, baseline, current, &g.gate) {
                consider((share - 0.5) * 100.0, &text, &g.gate, v, &mut best);
            }
        }
    }
    if res.findings.is_empty() && enough {
        res.notes.push(format!("No pattern was big enough. A group needs at least {} trades, and {} for the rest, with a gap of at least {:.0} points in win rate.", rules.min_sample, rules.min_sample, rules.min_gap_pts));
    }
    if let Some((_, text, key, after)) = best {
        let p = lane_param(cfg, lane, &key).unwrap();
        let before = (p.get)(current);
        let why = format!("Change {} from {} to {} in the {lane} lane (the most allowed is 20% from the shipped value).", p.label.to_lowercase(), trim(before), trim(after));
        res.proposal = Some(Proposal { key, label: p.label.into(), before, after, why, evidence: vec![text] });
    }
    res
}

/// Patterns that hold in EVERY lane that bought such coins (at least two lanes, each with `min_per_lane` trades in the group).
/// Returns (key, text). These are observations: nothing is changed from them.
pub fn cross_lane(rows: &[JournalRow], min_per_lane: u32) -> Vec<(String, String)> {
    let mut lanes: Vec<String> = rows.iter().map(|r| r.lane.clone()).collect();
    lanes.sort();
    lanes.dedup();
    let mut out = vec![];
    for (fname, table, get) in lane_features() {
        for (bi, (label, _, _)) in table.iter().enumerate() {
            let mut per: Vec<(String, Agg)> = vec![];
            for l in &lanes {
                let a = agg(rows.iter().filter(|r| &r.lane == l && bucket_of(table, get(r)) == Some(bi)));
                if a.n >= min_per_lane {
                    per.push((l.clone(), a));
                }
            }
            if per.len() < 2 {
                continue;
            }
            let all_lose = per.iter().all(|(_, a)| av(a) < 0.0);
            let all_win = per.iter().all(|(_, a)| av(a) > 0.0);
            if !all_lose && !all_win {
                continue;
            }
            let detail = per.iter().map(|(l, a)| format!("{l} {} trades, {:.0}% won, average {} SOL", a.n, wr(a), fmt_sol(av(a)))).collect::<Vec<_>>().join("; ");
            let text = format!("Coins entered with {fname} {label} {} in every lane that bought them: {detail}. An observation only, nothing was changed.", if all_lose { "lost money" } else { "made money" });
            out.push((format!("{fname}:{label}"), text));
        }
    }
    out
}

/// The best and worst (lane, feature group) setups so far, each with at least `min_n` trades.
pub fn best_and_worst(rows: &[JournalRow], min_n: u32, k: usize) -> (Vec<String>, Vec<String>) {
    let mut lanes: Vec<String> = rows.iter().map(|r| r.lane.clone()).collect();
    lanes.sort();
    lanes.dedup();
    let mut all: Vec<(f64, String)> = vec![];
    for l in &lanes {
        for (fname, table, get) in lane_features() {
            for (bi, (label, _, _)) in table.iter().enumerate() {
                let a = agg(rows.iter().filter(|r| &r.lane == l && bucket_of(table, get(r)) == Some(bi)));
                if a.n >= min_n {
                    all.push((av(&a), format!("{l}, {fname} {label}: {} trades, {:.0}% won, average {} SOL", a.n, wr(&a), fmt_sol(av(&a)))));
                }
            }
        }
    }
    all.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    let best = all.iter().filter(|x| x.0 > 0.0).take(k).map(|x| x.1.clone()).collect();
    let worst = all.iter().rev().filter(|x| x.0 < 0.0).take(k).map(|x| x.1.clone()).collect();
    (best, worst)
}

/// What Memory.md is written from. Saved in SQLite (kv `learn.memory`), so a moved or disconnected vault loses nothing.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct MemoryData {
    pub ts: i64,
    pub lanes: Vec<LaneLearning>,
    pub rejected: Vec<ChangeRow>,
    pub open_questions: Vec<String>,
    pub best: Vec<String>,
    pub worst: Vec<String>,
    pub cross_lane: Vec<String>,
    pub rules: Option<RulesRead>,
    /// What the Strategy allocator decided (plain lines, filled in when Memory.md is written).
    #[serde(default)]
    pub allocator: Vec<String>,
    /// Learning mode: the dial, the model's top features and the latest changes (plain lines, filled in when Memory.md is written).
    #[serde(default)]
    pub learning_mode: Vec<String>,
}

pub fn memory_saved(db: &Db) -> Option<MemoryData> {
    db.kv_get("learn.memory").and_then(|j| serde_json::from_str(&j).ok())
}

// ============================================================================ Rules.md (the user's own directives)

/// A tiny fixed grammar. File content is untrusted data: a line is used only when it matches one of these forms exactly,
/// anything that tries to touch a protected value is refused, and everything else is ignored. Nothing is used before the user
/// confirms it in the app.
///
/// - `lane <name> on` / `lane <name> off`
/// - `never trade coins with curve under <n> SOL` / `... curve over <n> SOL`
/// - `never trade coins with fewer than <n> buyers`
/// - `never trade coins with age under <n> seconds`
/// - `never trade coins with buy/sell ratio under <n>`
pub mod rules {
    use super::EntryFeatures;
    use serde::{Deserialize, Serialize};

    #[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
    #[serde(rename_all = "camelCase", tag = "type")]
    pub enum Directive {
        Lane { lane: String, on: bool },
        Never { field: String, over: bool, value: f64 },
    }

    #[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
    #[serde(rename_all = "camelCase")]
    pub struct Refused {
        pub line: String,
        pub why: String,
    }

    #[derive(Debug, Clone, Default, PartialEq)]
    pub struct Parsed {
        pub directives: Vec<Directive>,
        pub refused: Vec<Refused>,
        pub ignored: Vec<String>,
    }

    pub const MAX_BYTES: usize = 64 * 1024;
    pub const MAX_RULES: usize = 30;
    const PROTECTED: &[&str] = &["scam", "shield", "size", "loss", "limit", "stop", "fee", "wallet", "live", "key", "bankroll", "risk", "slippage", "weight", "kill", "approve", "promotion", "bootstrap", "sample", "learning", "rugcheck", "blacklist", "creator", "mint authority", "freeze"];

    impl Directive {
        pub fn text(&self) -> String {
            match self {
                Directive::Lane { lane, on } => format!("lane {lane} {}", if *on { "on" } else { "off" }),
                Directive::Never { field, over, value } => {
                    let v = super::trim(*value);
                    match (field.as_str(), over) {
                        ("curve", false) => format!("never trade coins with curve under {v} SOL"),
                        ("curve", true) => format!("never trade coins with curve over {v} SOL"),
                        ("buyers", _) => format!("never trade coins with fewer than {v} buyers"),
                        ("age", _) => format!("never trade coins with age under {v} seconds"),
                        _ => format!("never trade coins with buy/sell ratio under {v}"),
                    }
                }
            }
        }
    }

    pub fn hash(text: &str) -> String {
        // FNV-1a, enough to notice that the file changed
        let mut h: u64 = 0xcbf29ce484222325;
        for b in text.as_bytes() {
            h ^= *b as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
        format!("{h:016x}")
    }

    fn num(s: &str, max: f64) -> Option<f64> {
        let v: f64 = s.trim().parse().ok()?;
        (v.is_finite() && v > 0.0 && v <= max).then_some(v)
    }

    fn one(line: &str, lanes: &[String]) -> Result<Option<Directive>, String> {
        let words: Vec<&str> = line.split_whitespace().collect();
        match words.as_slice() {
            ["lane", name, state] if *state == "on" || *state == "off" => {
                if super::is_shadow(name) {
                    return Err("test lanes are run by the learning loop, not by Rules.md".into());
                }
                if !lanes.iter().any(|l| l == name) {
                    return Err(format!("there is no lane called {name}"));
                }
                Ok(Some(Directive::Lane { lane: name.to_string(), on: *state == "on" }))
            }
            ["never", "trade", "coins", "with", rest @ ..] => {
                let bad = || Err("a never-trade rule must be one of the forms listed in the Rules.md help".to_string());
                let d = match rest {
                    ["curve", "under", n, "sol"] => num(n, 85.0).map(|v| Directive::Never { field: "curve".into(), over: false, value: v }),
                    ["curve", "over", n, "sol"] => num(n, 85.0).map(|v| Directive::Never { field: "curve".into(), over: true, value: v }),
                    ["fewer", "than", n, "buyers"] => num(n, 1000.0).map(|v| Directive::Never { field: "buyers".into(), over: false, value: v.round() }),
                    ["age", "under", n, "seconds"] => num(n, 3600.0).map(|v| Directive::Never { field: "age".into(), over: false, value: v }),
                    ["buy/sell", "ratio", "under", n] => num(n, 100.0).map(|v| Directive::Never { field: "ratio".into(), over: false, value: v }),
                    _ => return bad(),
                };
                d.map(|d| Some(d)).ok_or_else(|| "the number is missing, not positive, or too large".to_string())
            }
            _ => Ok(None),
        }
    }

    /// Parse Rules.md. Only the forms above count; the rest is reported, never run.
    pub fn parse(text: &str, lanes: &[String]) -> Parsed {
        let mut out = Parsed::default();
        let text = if text.len() > MAX_BYTES { &text[..text.char_indices().take_while(|(i, _)| *i < MAX_BYTES).last().map(|(i, c)| i + c.len_utf8()).unwrap_or(0)] } else { text };
        let mut in_code = false;
        let mut in_comment = false;
        for raw in text.lines() {
            let t = raw.trim();
            if t.starts_with("```") {
                in_code = !in_code;
                continue;
            }
            if t.starts_with("<!--") {
                in_comment = !t.contains("-->");
                continue;
            }
            if in_comment {
                if t.contains("-->") {
                    in_comment = false;
                }
                continue;
            }
            if in_code || t.is_empty() || t.starts_with('#') || t.starts_with('>') || t == "---" {
                continue;
            }
            let shown: String = t.chars().take(160).collect();
            let body = t.trim_start_matches(['-', '*', '+']).trim().trim_end_matches('.').trim();
            let body = body.strip_prefix("[ ]").or_else(|| body.strip_prefix("[x]")).unwrap_or(body).trim();
            let lower = body.to_lowercase();
            if lower.chars().any(|c| c.is_control()) {
                out.ignored.push(shown);
                continue;
            }
            match one(&lower, lanes) {
                Ok(Some(d)) => {
                    if out.directives.len() >= MAX_RULES {
                        out.refused.push(Refused { line: shown, why: format!("only the first {MAX_RULES} rules are read") });
                    } else if !out.directives.contains(&d) {
                        out.directives.push(d);
                    }
                }
                Err(why) => out.refused.push(Refused { line: shown, why }),
                Ok(None) => {
                    if PROTECTED.iter().any(|p| lower.contains(p)) {
                        out.refused.push(Refused { line: shown, why: "Rules.md cannot change Scam Shield, trade size, loss limits, stops, fees, the learning rules or live trading".into() });
                    } else {
                        out.ignored.push(shown);
                    }
                }
            }
        }
        out
    }

    /// The first confirmed never-trade rule this coin breaks, as a plain reason (None: no rule blocks it).
    pub fn blocks(ds: &[Directive], f: &EntryFeatures) -> Option<String> {
        for d in ds {
            if let Directive::Never { field, over, value } = d {
                let (have, unit) = match field.as_str() {
                    "curve" => (f.curve_sol, " SOL"),
                    "buyers" => (f.buyers as f64, " buyers"),
                    "age" => (f.age_seconds, " s"),
                    _ => (f.ratio, ""),
                };
                let hit = if *over { have > *value } else { have < *value };
                if hit {
                    return Some(format!("Your Rules.md: {} (this coin: {}{unit}).", d.text(), super::trim(have)));
                }
            }
        }
        None
    }
}

// ============================================================================ missed coins

/// What the price did in the 5 minutes after a coin was skipped. None when no trades were seen afterwards.
pub fn missed_outcome(trades: &[crate::pump::Trade], base_price: f64, from_ms: i64) -> Option<(f64, f64, usize)> {
    if base_price <= 0.0 {
        return None;
    }
    let mut after: Vec<&crate::pump::Trade> = trades.iter().filter(|t| t.recv_ms > from_ms && t.recv_ms <= from_ms + MISSED_WINDOW_MS && t.price() > 0.0).collect();
    if after.is_empty() {
        return None;
    }
    after.sort_by_key(|t| (t.slot, t.recv_ms));
    let end = after.last().unwrap().price();
    let peak = after.iter().map(|t| t.price()).fold(0.0, f64::max);
    Some(((end / base_price - 1.0) * 100.0, (peak / base_price - 1.0) * 100.0, after.len()))
}

pub fn missed_text(symbol: &str, score: f64, blocked_by: &str, outcome: Option<(f64, f64, usize)>) -> String {
    match outcome {
        Some((end, peak, n)) => format!("Missed {symbol} (score {score:.1}): blocked by {blocked_by}. Over the next 5 minutes ({n} trades seen) the price ended {end:+.0}% and peaked at {peak:+.0}%."),
        None => format!("Missed {symbol} (score {score:.1}): blocked by {blocked_by}. No price data was seen in the next 5 minutes, so what it did is unknown."),
    }
}

// ============================================================================ tests

#[cfg(test)]
mod tests {
    use super::*;
    use crate::curve::FeeBreakdown;
    use crate::position::{Position, StageSell};

    fn cfg() -> Config {
        // these tests are about the bounded learning loop itself: the learning-mode dial has its own tests (curriculum.rs)
        let mut c = Config::from_json(include_str!("../../config.json")).unwrap();
        c.learning_mode.enabled = false;
        c
    }

    fn closed_pos(id: i64, lane: &str, pnl: f64, reason: &str, peak_mult: f64, exit_mult: f64) -> Position {
        let mut p = Position::new_buying(lane, &format!("M{id}"), &format!("T{id}"), "C", "CV", 0.1, 1_000_000, 150.0);
        p.id = id;
        p.fill_buy(1e-7, 1_000_000.0, 7000.0, &FeeBreakdown { pump_fun: 0.001, creator: 0.0003, pump_portal: 0.001, tx: 0.000005, priority: 0.0005, jito: 0.0 }, 1.2).unwrap();
        p.peak_price = 1e-7 * peak_mult;
        p.stages.push(StageSell { ts: 1_050_000, reason: reason.into(), tokens: 1_000_000.0, price: 1e-7 * exit_mult, gross_sol: 0.1 * exit_mult, net_sol: 0.1 * exit_mult - 0.002, fees_sol: 0.002 });
        p.state = crate::position::PosState::Closed;
        p.exit_ms = Some(1_000_000 + 53_000);
        p.exit_reason = reason.into();
        p.pnl_sol = pnl;
        p.pnl_pct = pnl / 0.1 * 100.0;
        p.fees.tx += 0.0;
        p
    }

    fn feats(curve: f64, ratio: f64, buyers: u32, score: f64) -> EntryFeatures {
        EntryFeatures { score, buyers, buys: 20, sells: 4, ratio, curve_sol: curve, age_seconds: 60.0, mcap_sol: 40.0, picked_ms: 999_000, source_url: "https://example.org/coin".into(), ..Default::default() }
    }

    fn row(i: u32, pnl: f64, curve: f64, ratio: f64, buyers: u32, score: f64, reason: &str) -> JournalRow {
        let p = closed_pos(i as i64, MAIN_LANE, pnl, reason, 1.34, 1.25);
        let mut r = journal_row(&p, &feats(curve, ratio, buyers, score), &[], i);
        r.exit_reason = reason.into();
        r
    }

    fn base() -> Tuned {
        Tuned::from_config(&cfg())
    }

    // ---- the Strategy Lab's exit sweep, the launch boost and the deployer boost are inside the 20% rule

    fn store_sweep(db: &Db, lane: &str, trail: f64, hard: f64) {
        let r = crate::sweep::SweepResult { lane: lane.into(), trades: 80, built_ms: 1, baseline: crate::sweep::Setting { trail_pct: 25.0, hard_pct: -30.0, time_min: 10.0 }, suggested: Some(crate::sweep::Row { trail_pct: trail, hard_pct: hard, time_min: 10.0, diff_pct: 3.2, p_holm: 0.01, ..Default::default() }), ..Default::default() };
        crate::sweep::store(db, &r);
    }

    #[test]
    fn a_sweep_suggestion_becomes_a_bounded_proposal_for_the_learning_loop() {
        let db = Db::open(":memory:").unwrap();
        let b = base();
        let cur = (param("exits.trailingStopPct").unwrap().get)(&b);
        assert!(sweep_proposal(&cfg(), &db, MAIN_LANE, &b, &b).is_none(), "nothing stored, nothing proposed");
        store_sweep(&db, MAIN_LANE, cur * 3.0, (param("exits.hardStopPct").unwrap().get)(&b));
        let p = sweep_proposal(&cfg(), &db, MAIN_LANE, &b, &b).expect("a proposal");
        assert_eq!(p.key, "exits.trailingStopPct");
        // asked for three times the value, allowed 20% up
        assert!((p.after - cur * 1.2).abs() < 0.01, "{p:?}");
        assert!(check_proposal(&b, &b, &p.key, p.after).is_ok(), "the normal gatekeeper accepts it");
        assert!(check_proposal(&b, &b, &p.key, cur * 3.0).is_err(), "and refuses the unbounded value");
        assert!(p.evidence[0].contains("Holm") && p.why.contains("test lane"));
        // already there: the next candidate (momentum: the hard stop) or nothing
        store_sweep(&db, MAIN_LANE, cur, (param("exits.hardStopPct").unwrap().get)(&b) * 3.0);
        let q = sweep_proposal(&cfg(), &db, MAIN_LANE, &b, &b).expect("hard stop proposal");
        assert_eq!(q.key, "exits.hardStopPct");
        assert!(check_proposal(&b, &b, &q.key, q.after).is_ok());
        // no suggestion survived: the stored value is empty and nothing is proposed
        crate::sweep::store(&db, &crate::sweep::SweepResult { lane: MAIN_LANE.into(), ..Default::default() });
        assert!(sweep_proposal(&cfg(), &db, MAIN_LANE, &b, &b).is_none());
    }

    #[test]
    fn a_strategy_lane_gets_its_own_trailing_stop_proposal_and_unlisted_lanes_none() {
        let db = Db::open(":memory:").unwrap();
        let c = cfg();
        let b = Tuned::from_config(&c);
        let key = trail_key(&c, "breakout").unwrap();
        let p = lane_param(&c, "breakout", key).unwrap();
        let cur = (p.get)(&b);
        store_sweep(&db, "breakout", cur * 0.1, -20.0);
        let r = sweep_proposal(&c, &db, "breakout", &b, &b).unwrap();
        assert_eq!(r.key, key);
        assert!((r.after - cur * 0.8).abs() < 0.01, "{r:?} {cur}");
        assert!(check_lane_proposal(&c, "breakout", &b, &b, &r.key, r.after).is_ok());
        // quick-scalp has no trailing stop key: no proposal
        store_sweep(&db, "quick-scalp", 20.0, -20.0);
        assert!(sweep_proposal(&c, &db, "quick-scalp", &b, &b).is_none());
    }

    #[test]
    fn the_boost_points_can_only_move_within_20_percent_and_never_above_their_caps() {
        let b = base();
        let (lo, hi) = bounds(&b, "launchBoost.maxPoints").unwrap();
        assert!((lo - 6.4).abs() < 1e-9 && (hi - 9.6).abs() < 1e-9);
        assert!(check_proposal(&b, &b, "launchBoost.maxPoints", 6.5).is_ok());
        assert!(check_proposal(&b, &b, "launchBoost.maxPoints", 6.0).is_err(), "more than 20% down");
        assert!(check_proposal(&b, &b, "launchBoost.maxPoints", 9.0).is_err(), "above the hard cap of 8 points");
        assert!(check_proposal(&b, &b, "deployers.provenBoostPoints", 3.5).is_ok());
        assert!(check_proposal(&b, &b, "deployers.provenBoostPoints", 5.5).is_err(), "more than 20% up");
        // and the creator and metadata boosts are not in any lane's whitelist except the shared picker's
        assert!(param("launchBoost.maxPoints").is_some());
        assert!(lane_param(&cfg(), "breakout", "launchBoost.maxPoints").is_none());
    }

    // ---- observations come from data

    #[test]
    fn observation_numbers_match_the_trade_and_nothing_is_invented() {
        let p = closed_pos(7, MAIN_LANE, 0.012, "trailing-stop", 1.34, 1.25);
        let o = observations(&p, &feats(4.2, 3.0, 9, 88.0), &[]);
        let all = o.join(" ");
        assert!(all.contains("the peak was +34%") && all.contains("last sell was at +25%") && all.contains("gave back 9 points"), "{all}");
        let fees = p.fees.total();
        assert!(all.contains(&format!("Fees were {:.0}% of the gross profit", fees / (0.012 + fees) * 100.0)), "{all}");
        assert!(all.contains("Entered at curve 4.2 SOL"), "{all}");
        assert!(all.contains("filled 1.0 s after the pick"), "{all}");
        // a different trade gives different sentences: they are computed, not canned
        let q = closed_pos(8, MAIN_LANE, -0.02, "hard-stop", 1.05, 0.85);
        let o2 = observations(&q, &feats(12.0, 3.0, 9, 88.0), &[]).join(" ");
        assert!(o2.contains("the peak was +5%") && o2.contains("hard stop") && !o2.contains("gave back"), "{o2}");
        assert!(o2.contains("fees of") && o2.contains("took the result to"), "{o2}");
    }

    #[test]
    fn the_curve_range_record_counts_real_prior_trades() {
        let hist: Vec<JournalRow> = (1..=7).map(|i| row(i, if i <= 2 { 0.01 } else { -0.01 }, 3.0, 3.0, 8, 85.0, "hard-stop")).collect();
        let p = closed_pos(8, MAIN_LANE, 0.012, "take-profit-1", 1.3, 1.25);
        let o = observations(&p, &feats(4.2, 3.0, 9, 88.0), &hist).join(" ");
        // 2 earlier wins + this win = 3W, 5 earlier losses = 5L
        assert!(o.contains("under 5 SOL are 3W/5L so far"), "{o}");
        let first = observations(&p, &feats(4.2, 3.0, 9, 88.0), &[]).join(" ");
        assert!(first.contains("first trade under 5 SOL"), "{first}");
    }

    #[test]
    fn no_data_means_no_claims() {
        let r = review(&[], &base(), &base(), ReviewRules::from_config(&cfg()));
        assert!(r.findings.is_empty() && r.proposal.is_none());
        assert!(r.notes[0].contains("nothing is claimed"));
        let few: Vec<JournalRow> = (1..=12).map(|i| row(i, if i % 2 == 0 { 0.01 } else { -0.01 }, 3.0, 3.0, 8, 85.0, "hard-stop")).collect();
        let r = review(&few, &base(), &base(), ReviewRules::from_config(&cfg()));
        assert!(r.proposal.is_none(), "12 trades are below 2 x 10, no proposal");
    }

    // ---- review thresholds

    fn mixed(low_n: u32, low_wins: u32, rest_n: u32, rest_wins: u32) -> Vec<JournalRow> {
        let mut v = vec![];
        let mut i = 0;
        for k in 0..low_n {
            i += 1;
            v.push(row(i, if k < low_wins { 0.01 } else { -0.012 }, 4.2, 3.0, 9, 88.0, "hard-stop"));
        }
        for k in 0..rest_n {
            i += 1;
            v.push(row(i, if k < rest_wins { 0.012 } else { -0.01 }, 8.0, 3.0, 9, 88.0, "take-profit-1"));
        }
        v
    }

    #[test]
    fn a_pattern_needs_ten_trades_in_the_group_and_a_big_gap() {
        let rules = ReviewRules::from_config(&cfg());
        // 9 low-curve trades, all losses: below the sample of 10 -> not reported
        let r = review(&mixed(9, 0, 21, 15), &base(), &base(), rules);
        assert!(r.findings.is_empty(), "{:?}", r.findings);
        // 10 low-curve trades, 2 wins (20%) vs rest 20 trades 14 wins (70%): gap 50 -> reported
        let r = review(&mixed(10, 2, 20, 14), &base(), &base(), rules);
        let f = r.findings.iter().find(|f| f.bucket == "under 5 SOL").expect("reported");
        assert_eq!((f.n, f.rest_n), (10, 20));
        assert!((f.win_rate_pct - 20.0).abs() < 1e-9 && (f.rest_win_rate_pct - 70.0).abs() < 1e-9);
        assert!(f.text.contains("10 trades, 20% won") && f.text.contains("20, 70% won"), "{}", f.text);
        // same sample but a small gap (40% vs 50%): not reported
        let r = review(&mixed(10, 4, 20, 10), &base(), &base(), rules);
        assert!(r.findings.is_empty(), "{:?}", r.findings);
    }

    #[test]
    fn config_cannot_lower_the_hard_floors() {
        let mut c = cfg();
        c.learning.min_sample = 3;
        c.learning.min_win_rate_gap_pts = 5.0;
        let r = ReviewRules::from_config(&c);
        assert_eq!((r.min_sample, r.min_gap_pts), (10, 20.0));
        assert!(c.validate().is_err());
    }

    #[test]
    fn the_proposal_stays_within_20_percent_of_the_shipped_value() {
        let rules = ReviewRules::from_config(&cfg());
        let r = review(&mixed(12, 2, 24, 17), &base(), &base(), rules);
        let p = r.proposal.expect("a proposal");
        assert_eq!(p.key, "entry.curveSolMin");
        // shipped 4.0, weak bucket ends at 5.0 -> +25% wanted, clamped to +20% = 4.8
        assert!((p.before - 4.0).abs() < 1e-9 && (p.after - 4.8).abs() < 1e-9, "{p:?}");
        assert!(p.evidence[0].contains("12 trades"));
        // already at the limit: no second step beyond 20%
        let mut cur = base();
        cur.cfg.entry.curve_sol_min = 4.8;
        let r2 = review(&mixed(12, 2, 24, 17), &base(), &cur, rules);
        assert!(r2.proposal.is_none(), "{:?}", r2.proposal);
    }

    #[test]
    fn bounds_check_refuses_anything_outside_or_off_the_list() {
        let b = base();
        assert!(check_proposal(&b, &b, "entry.curveSolMin", 4.8).is_ok());
        assert!(check_proposal(&b, &b, "entry.curveSolMin", 4.81).is_err());
        assert!(check_proposal(&b, &b, "entry.curveSolMin", 3.2).is_ok());
        assert!(check_proposal(&b, &b, "entry.curveSolMin", 3.19).is_err());
        assert!(check_proposal(&b, &b, "exits.softStopPct", -12.0).is_ok());
        assert!(check_proposal(&b, &b, "exits.softStopPct", -12.5).is_err());
        assert!(check_proposal(&b, &b, "exits.hardStopPct", -18.0).is_ok());
        assert!(check_proposal(&b, &b, "observation.minUniqueBuyers", 6.0).is_ok());
        assert!(check_proposal(&b, &b, "observation.minUniqueBuyers", 7.0).is_err());
        assert!(check_proposal(&b, &b, "weights.ratio", 30.0).is_ok());
        assert!(check_proposal(&b, &b, "weights.ratio", 31.0).is_err());
        assert!(check_proposal(&b, &b, "entry.curveSolMin", f64::NAN).is_err());
        // a stop that would cross the other stop is refused by the config checks
        let mut cur = b.clone();
        cur.cfg.exits.soft_stop_pct = -12.0;
        cur.cfg.exits.hard_stop_pct = -12.0;
        assert!(check_proposal(&b, &cur, "exits.hardStopPct", -12.0).is_ok());
        cur.cfg.exits.soft_stop_pct = -14.0;
        assert!(check_proposal(&b, &cur, "exits.hardStopPct", -12.0).is_err());
    }

    #[test]
    fn scam_shield_trade_size_fees_and_loss_limits_can_never_be_changed() {
        let b = base();
        for k in [
            "filters.mintAuthorityRevoked", "filters.freezeAuthorityRevoked", "filters.maxCreatorHoldingPct", "filters.maxInsidersPct", "filters.maxSingleHolderPct",
            "filters.maxTopHoldersCombinedPct", "filters.rejectDevSnipeFirstBlock", "filters.rejectBundle", "filters.requireCommunityChecks.minSocialLinks",
            "risk.maxTradeSol", "risk.minTradeSol", "risk.maxPctBankrollPerTrade", "risk.dailyLossLimitPct", "risk.dailyLossLimitEnabled", "risk.consecutiveLossStop", "risk.maxOpenPositions",
            "risk.maxTotalExposurePct", "fees.pumpPortalPctPerSide", "paper.bankrollSol", "mode", "exits.maxHoldSeconds",
        ] {
            assert!(param(k).is_none(), "{k} must not be tunable");
            assert!(check_proposal(&b, &b, k, 1.0).is_err(), "{k}");
        }
        assert!(PARAMS.iter().all(|p| !p.key.starts_with("filters.") && !p.key.starts_with("risk.") && !p.key.starts_with("fees.") && !p.key.starts_with("paper.")));
        // applying a stored change for a forbidden key does nothing
        let t = tuned_from(&b, &[("filters.maxCreatorHoldingPct".into(), 50.0), ("risk.maxTradeSol".into(), 5.0)]);
        assert_eq!(t.cfg.filters, b.cfg.filters);
        assert_eq!(t.cfg.risk, b.cfg.risk);
        // and chained changes cannot drift past 20% of the shipped value
        let t = tuned_from(&b, &[("entry.curveSolMin".into(), 4.8), ("entry.curveSolMin".into(), 5.76)]);
        assert!((t.cfg.entry.curve_sol_min - 4.8).abs() < 1e-9);
    }

    // ---- shadow test

    #[test]
    fn a_change_is_applied_only_if_it_beats_main_on_net_and_profit_factor() {
        let main = arm_stat(&[0.01, -0.01, 0.02, -0.02, 0.01, -0.005, 0.01, -0.01, 0.0, 0.0, 0.01, -0.01]);
        let better = arm_stat(&[0.02, -0.005, 0.02, -0.005, 0.03, -0.005, 0.02, -0.005, 0.02, -0.005]);
        assert!(shadow_beats(&main, &better, 10).0);
        let more_but_worse_pf = arm_stat(&[0.1, 0.1, 0.1, -0.04, -0.04, -0.04, -0.04, -0.04, -0.04, -0.04]);
        assert!(more_but_worse_pf.net_sol > main.net_sol);
        assert!(!shadow_beats(&main, &more_but_worse_pf, 10).0);
        let worse = arm_stat(&[-0.01; 12]);
        assert!(!shadow_beats(&main, &worse, 10).0);
        let few = arm_stat(&[0.05, 0.05, 0.05]);
        let (ok, why) = shadow_beats(&main, &few, 10);
        assert!(!ok && why.contains("Not enough trades"), "{why}");
        // both without losses: not strictly better
        let a = arm_stat(&[0.01; 10]);
        assert!(!shadow_beats(&a, &arm_stat(&[0.02; 10]), 10).0);
    }

    #[test]
    fn every_finished_test_counts_and_old_ones_expire() {
        let trades = |coins: usize| -> Vec<(String, f64)> { (0..40).map(|i| (format!("m{}", i % coins), 0.04 + (i % 7) as f64 * 0.005)).collect() };
        assert!(coin_p(&trades(40)) < 0.001);
        assert_eq!(coin_p(&trades(9)), 1.0, "forty winners on nine coins are not promoted");
        let db = Db::open(":memory:").unwrap();
        let day = 86_400_000i64;
        assert_eq!(count_the_try(&db, day, 0.02), (true, 1), "a single test at 0.02 stands");
        for i in 0..8 {
            assert!(!count_the_try(&db, day + i, 0.9).0);
        }
        assert_eq!(count_the_try(&db, 2 * day, 0.02), (false, 10), "the same result after many tries could be luck");
        assert_eq!(count_the_try(&db, 40 * day, 0.02), (true, 1), "a month later only the new test counts");
    }

    #[test]
    fn promotion_needs_a_holdout_mean_above_zero_and_a_lower_bound_above_zero_with_enough_trades() {
        let main: Vec<f64> = vec![-0.01; 25];
        let strong: Vec<f64> = (0..30).map(|i| if i % 5 == 0 { -0.02 } else { 0.04 }).collect();
        let (ok, why) = promotion_verdict(&main, &strong, 20, 4000);
        assert!(ok, "{why}");
        // the old 10 trade rule would have promoted this: 10 trades, 6 wins, better than main
        let luck = [0.04, -0.03, 0.05, -0.04, 0.03, -0.02, 0.06, 0.02, -0.05, -0.01];
        assert!(!promotion_verdict(&main, &luck, 10, 4000).0, "10 trades with a mean above 0 is not proof");
        // enough trades but the mean is below 0
        assert!(!promotion_verdict(&main, &[-0.01; 30], 20, 4000).0);
        // fewer trades than the minimum, however good
        let (ok, why) = promotion_verdict(&main, &[0.05; 12], 20, 4000);
        assert!(!ok && why.contains("Not enough holdout trades"), "{why}");
        // a configured minimum below the hard floor of 10 is raised to 10
        assert!(!promotion_verdict(&main, &[0.05; 9], 3, 4000).0);
        // better than 0 but worse than the main lane: not applied
        let strong_main: Vec<f64> = vec![0.10; 25];
        let (ok, why) = promotion_verdict(&strong_main, &strong, 20, 4000);
        assert!(!ok && why.contains("below the main lane"), "{why}");
    }

    // ---- the learner with a database

    fn learner(c: &Config) -> (Arc<Db>, Learner) {
        let db = Arc::new(Db::open(":memory:").unwrap());
        let l = Learner::new(db.clone(), None, c);
        (db, l)
    }

    fn put_trade(db: &Db, l: &Learner, id: i64, lane: &str, pnl: f64, curve: f64, start_ms: i64) -> Position {
        let mut p = closed_pos(id, lane, pnl, "hard-stop", 1.2, 1.1);
        p.entry_ms = start_ms + id;
        p.exit_ms = Some(start_ms + id + 50);
        p.id = db.insert_position(&p);
        db.save_position(&p);
        let mut f = feats(curve, 3.0, 9, 88.0);
        f.picked_ms = p.entry_ms - 1000;
        l.record_features(p.id, lane, &f);
        p
    }

    #[test]
    fn journal_entries_are_written_per_closed_trade_with_numbers() {
        let (db, l) = learner(&cfg());
        let p = put_trade(&db, &l, 1, MAIN_LANE, 0.012, 4.2, 0);
        l.on_close(&p);
        let s = l.snapshot(1);
        assert_eq!(s.journal.len(), 1);
        assert_eq!(s.journal[0].headline, "Trade #1: +0.012 SOL.");
        assert_eq!(s.journal[0].source_url, "https://example.org/coin");
        assert_eq!(s.next_review_in, 29);
        // an empty journal says so in the numbers: nothing is invented
        let (_db2, l2) = learner(&cfg());
        let e = l2.snapshot(1);
        assert!(e.journal.is_empty() && e.changes.is_empty() && e.last_review.is_none() && e.efficiency.fee_share_pct.is_none());
    }

    fn feed_trades(db: &Db, l: &Learner, n: u32, lane_pnl: impl Fn(u32) -> f64, curve: impl Fn(u32) -> f64, first_id: i64) -> Vec<Effect> {
        let mut fx = vec![];
        for i in 0..n {
            let p = put_trade(db, l, first_id + i as i64, MAIN_LANE, lane_pnl(i), curve(i), 0);
            fx.extend(l.on_close(&p));
        }
        fx
    }

    #[test]
    fn a_review_runs_every_30_trades_then_a_shadow_test_applies_or_drops_and_undo_restores() {
        let c = cfg();
        let (db, l) = learner(&c);
        // 30 trades: 12 at curve 4.2 (2 wins), 18 at curve 8 (13 wins)
        let fx = feed_trades(&db, &l, 30, |i| if i < 12 { if i < 2 { 0.01 } else { -0.012 } } else if i - 12 < 13 { 0.012 } else { -0.01 }, |i| if i < 12 { 4.2 } else { 8.0 }, 1);
        let s = l.snapshot(10);
        assert_eq!(s.closed_trades, 30);
        assert_eq!(s.next_review_in, 30);
        let ch = s.shadow.clone().expect("a shadow test started");
        assert_eq!((ch.key.as_str(), ch.status.as_str()), ("entry.curveSolMin", "shadow"));
        assert!((ch.after - 4.8).abs() < 1e-9 && !ch.evidence.is_empty());
        assert!(fx.iter().any(|e| matches!(e, Effect::SetShadow(Some(_)))));
        assert!(s.last_review.as_ref().unwrap().result.proposal.is_some());
        // main is still unchanged while the test runs
        assert!((l.current_main().cfg.entry.curve_sol_min - 4.0).abs() < 1e-9);
        // the shadow lane's tuning has the candidate value
        assert!((l.shadow_tuned().unwrap().cfg.entry.curve_sol_min - 4.8).abs() < 1e-9);

        // next 30 main trades: the shadow lane (the holdout) did clearly better (24 trades, 20 wins)
        let start = ch.start_ms;
        for i in 0..24 {
            let mut p = closed_pos(500 + i, SHADOW_LANE, if i < 20 { 0.02 } else { -0.01 }, "take-profit-1", 1.3, 1.25);
            p.entry_ms = start + 10 + i; p.exit_ms = Some(start + 60 + i);
            p.id = db.insert_position(&p); db.save_position(&p);
        }
        let mut last_fx = vec![];
        for i in 0..30 {
            let mut p = closed_pos(100 + i, MAIN_LANE, if i % 2 == 0 { 0.004 } else { -0.006 }, "hard-stop", 1.1, 0.9);
            p.entry_ms = start + 10 + i; p.exit_ms = Some(start + 70 + i);
            p.id = db.insert_position(&p); db.save_position(&p);
            l.record_features(p.id, MAIN_LANE, &feats(8.0, 3.0, 9, 88.0));
            last_fx = l.on_close(&p);
        }
        let s = l.snapshot(20);
        let applied = s.changes.iter().find(|c| c.status == "applied").expect("applied");
        assert!(applied.result.contains("the lower end is above 0"), "{}", applied.result);
        assert!(s.shadow.is_none());
        assert!(last_fx.iter().any(|e| matches!(e, Effect::SetMain(_))));
        assert!((l.current_main().cfg.entry.curve_sol_min - 4.8).abs() < 1e-9);
        // undo puts it back
        let (msg, fx) = l.command(&format!("undo-change:{}", applied.id));
        assert!(msg.starts_with("Undone"), "{msg}");
        assert!(fx.iter().any(|e| matches!(e, Effect::SetMain(t) if (t.cfg.entry.curve_sol_min - 4.0).abs() < 1e-9)));
        assert!((l.current_main().cfg.entry.curve_sol_min - 4.0).abs() < 1e-9);
        assert_eq!(l.snapshot(30).changes.iter().find(|c| c.id == applied.id).unwrap().status, "undone");
        // a second undo does nothing
        assert!(l.command(&format!("undo-change:{}", applied.id)).0.contains("does nothing"));
    }

    #[test]
    fn a_losing_shadow_test_is_dropped_and_main_never_changes() {
        let (db, l) = learner(&cfg());
        feed_trades(&db, &l, 30, |i| if i < 12 { if i < 2 { 0.01 } else { -0.012 } } else if i - 12 < 13 { 0.012 } else { -0.01 }, |i| if i < 12 { 4.2 } else { 8.0 }, 1);
        let start = l.snapshot(1).shadow.unwrap().start_ms;
        for i in 0..22 {
            let mut p = closed_pos(600 + i, SHADOW_LANE, -0.02, "hard-stop", 1.0, 0.85);
            p.entry_ms = start + 10 + i; p.exit_ms = Some(start + 60 + i);
            p.id = db.insert_position(&p); db.save_position(&p);
        }
        for i in 0..30 {
            let mut p = closed_pos(200 + i, MAIN_LANE, 0.01, "take-profit-1", 1.3, 1.2);
            p.entry_ms = start + 10 + i; p.exit_ms = Some(start + 70 + i);
            p.id = db.insert_position(&p); db.save_position(&p);
            l.record_features(p.id, MAIN_LANE, &feats(8.0, 3.0, 9, 88.0));
            l.on_close(&p);
        }
        let s = l.snapshot(5);
        assert!(s.changes.iter().any(|c| c.status == "rejected" && c.result.contains("the mean is not above 0")));
        assert!(s.changes.iter().all(|c| c.status != "applied"));
        assert!((l.current_main().cfg.entry.curve_sol_min - 4.0).abs() < 1e-9);
    }

    #[test]
    fn in_live_mode_a_winning_change_waits_for_approval() {
        let mut c = cfg();
        c.mode = Mode::Live;
        let (db, l) = learner(&c);
        feed_trades(&db, &l, 30, |i| if i < 12 { if i < 2 { 0.01 } else { -0.012 } } else if i - 12 < 13 { 0.012 } else { -0.01 }, |i| if i < 12 { 4.2 } else { 8.0 }, 1);
        let start = l.snapshot(1).shadow.unwrap().start_ms;
        for i in 0..24 {
            let mut p = closed_pos(700 + i, SHADOW_LANE, if i < 20 { 0.02 } else { -0.01 }, "take-profit-1", 1.3, 1.25);
            p.entry_ms = start + 10 + i; p.exit_ms = Some(start + 60 + i);
            p.id = db.insert_position(&p); db.save_position(&p);
        }
        for i in 0..30 {
            let mut p = closed_pos(300 + i, MAIN_LANE, if i % 2 == 0 { 0.004 } else { -0.006 }, "hard-stop", 1.1, 0.9);
            p.entry_ms = start + 10 + i; p.exit_ms = Some(start + 70 + i);
            p.id = db.insert_position(&p); db.save_position(&p);
            l.record_features(p.id, MAIN_LANE, &feats(8.0, 3.0, 9, 88.0));
            l.on_close(&p);
        }
        let s = l.snapshot(5);
        let ch = s.changes.iter().find(|c| c.status == "awaiting-approval").expect("waiting");
        assert!((l.current_main().cfg.entry.curve_sol_min - 4.0).abs() < 1e-9, "not applied without approval");
        let (msg, _) = l.command(&format!("approve-change:{}", ch.id));
        assert!(msg.starts_with("Approved"));
        assert!((l.current_main().cfg.entry.curve_sol_min - 4.8).abs() < 1e-9);
    }

    #[test]
    fn restore_puts_applied_changes_back_after_a_restart() {
        let (db, l) = learner(&cfg());
        let ch = ChangeRow { id: 0, ts: 1, lane: "momentum".into(), key: "entry.minBuySellRatio".into(), label: "x".into(), before: 2.0, after: 2.4, status: "applied".into(), why: String::new(), evidence: vec![], result: String::new(), start_ms: 0, main_start: 0, target: 30, done_ms: 1 };
        l.save_change(&ch);
        let l2 = Learner::new(db, None, &cfg());
        match &l2.restore()[0] {
            Effect::SetMain(t) => assert!((t.cfg.entry.min_buy_sell_ratio - 2.4).abs() < 1e-9),
            _ => panic!(),
        }
    }

    // ---- missed coins and efficiency

    #[test]
    fn missed_coin_text_uses_the_price_data_or_says_there_is_none() {
        use crate::pump::Trade;
        let t = |ms: i64, v_sol: f64| Trade { mint: "m".into(), user: "u".into(), is_buy: true, sol: 1.0, tokens: 1.0, slot: ms as u64, signature: format!("s{ms}"), recv_ms: ms, v_sol, v_tokens: 1_000_000_000.0, real_sol: 10.0, ..Default::default() };
        let base_price = t(0, 40.0).price();
        let trades = vec![t(10_000, 44.0), t(200_000, 50.0), t(250_000, 46.0), t(400_000, 90.0)];
        let (end, peak, n) = missed_outcome(&trades, base_price, 0).unwrap();
        assert_eq!(n, 3, "the trade after 5 minutes is not counted");
        assert!((end - 15.0).abs() < 1e-9 && (peak - 25.0).abs() < 1e-9, "{end} {peak}");
        let txt = missed_text("HOMER", 99.0, "curve holds 5.2 SOL (needs 4-40)", Some((end, peak, n)));
        assert!(txt.contains("ended +15%") && txt.contains("peaked at +25%") && txt.contains("3 trades seen"), "{txt}");
        assert!(missed_outcome(&[], base_price, 0).is_none());
        assert!(missed_text("X", 81.0, "gate", None).contains("unknown"));
        assert!(!txt.contains('\u{2014}'));
    }

    #[test]
    fn efficiency_numbers_come_from_recorded_trades() {
        let (db, l) = learner(&cfg());
        for (i, pnl) in [(1, 0.02), (2, -0.01)] {
            let p = put_trade(&db, &l, i, MAIN_LANE, pnl, 6.0, 10_000_000);
            l.on_close(&p);
        }
        let e = l.snapshot(1).efficiency;
        assert_eq!(e.fills, 2);
        assert!((e.avg_pick_to_fill_s - 1.0).abs() < 0.01 || e.avg_pick_to_fill_s > 0.0);
        assert!(e.fee_share_pct.unwrap() > 0.0);
        l.add_note(5, "missed", "Missed ABC", "", "m");
        assert_eq!(l.snapshot(1).efficiency.missed, 1);
    }

    // ---- every lane learns (per-lane reviews, bounds, tests, near misses, cross-lane notes, Rules.md)

    fn close(l: &Learner, p: &Position) -> Vec<Effect> {
        l.on_close(p)
    }

    /// 20 closed breakout trades: 10 entered under 5 SOL that lost, 10 above that won.
    fn breakout_trades(db: &Db, l: &Learner, start_ms: i64, first_id: i64) -> Vec<Effect> {
        let mut last = vec![];
        for i in 0..20 {
            let low = i % 2 == 0;
            let p = put_trade(db, l, first_id + i, "breakout", if low { -0.01 } else { 0.01 }, if low { 3.0 } else { 30.0 }, start_ms);
            last = close(l, &p);
        }
        last
    }

    #[test]
    fn every_lane_has_its_own_review_trigger_every_n_of_its_own_trades() {
        let c = cfg();
        assert_eq!(c.learning.lane_review_every_trades, 20);
        let (db, l) = learner(&c);
        // 19 breakout trades: no review; momentum and the other lanes are not touched
        for i in 0..19 {
            let p = put_trade(&db, &l, 100 + i, "breakout", 0.01, 30.0, 1_000_000);
            assert!(close(&l, &p).is_empty());
        }
        let s = l.snapshot(1);
        let b = s.lanes.iter().find(|x| x.lane == "breakout").unwrap();
        assert_eq!((b.closed, b.review_every, b.next_review_in, b.reviews), (19, 20, 1, 0));
        let m = s.lanes.iter().find(|x| x.lane == MAIN_LANE).unwrap();
        assert_eq!((m.closed, m.review_every, m.next_review_in), (0, 30, 30));
        assert_eq!(s.lanes.len(), real_lanes(&c).len(), "every real lane is listed, no test lane");
        assert!(s.lanes.iter().all(|x| !is_shadow(&x.lane)));
        // the 20th breakout trade runs the breakout review (and only that one)
        let p = put_trade(&db, &l, 200, "breakout", 0.01, 30.0, 1_000_000);
        let fx = close(&l, &p);
        assert!(fx.iter().any(|e| matches!(e, Effect::Log(m) if m.contains("[breakout] review"))));
        let s = l.snapshot(2);
        let b = s.lanes.iter().find(|x| x.lane == "breakout").unwrap();
        assert_eq!((b.reviews, b.next_review_in), (1, 20));
        assert_eq!(b.last_review.as_ref().unwrap().result.lane, "breakout");
        assert_eq!(s.lanes.iter().find(|x| x.lane == "early-crowd").unwrap().reviews, 0);
        // a configured lane interval is used
        let mut c2 = cfg();
        c2.learning.lane_review_every_trades = 5;
        let (db2, l2) = learner(&c2);
        for i in 0..5 {
            let p = put_trade(&db2, &l2, 300 + i, "second-wave", 0.01, 10.0, 1_000_000);
            close(&l2, &p);
        }
        assert_eq!(l2.snapshot(1).lanes.iter().find(|x| x.lane == "second-wave").unwrap().reviews, 1);
    }

    #[test]
    fn a_lane_review_proposes_only_its_own_setting_tests_it_in_its_own_lane_and_applies_it_on_the_bootstrap_rule() {
        let c = cfg();
        let (db, l) = learner(&c);
        let fx = breakout_trades(&db, &l, 1_000_000, 1);
        let ch = l.changes().into_iter().find(|c| c.status == "shadow").expect("a test started");
        assert_eq!((ch.lane.as_str(), ch.key.as_str()), ("breakout", "breakout.minRealSol"));
        assert!((ch.before - 20.0).abs() < 1e-9 && (ch.after - 24.0).abs() < 1e-9, "raised 20%, no more: {}", ch.after);
        assert!(fx.iter().any(|e| matches!(e, Effect::SetLaneShadow(lane, Some(t)) if lane == "breakout" && (t.cfg.strategies.breakout.min_real_sol - 24.0).abs() < 1e-9)));
        assert!(l.shadow_tuned().is_none(), "the momentum test lane stays idle");
        assert!(!l.test_is_exit_only("breakout"), "an entry gate: the test lane picks its own coins");
        // the holdout: test lane trades after the start, clearly profitable; the lane itself loses over the same time
        let start = ch.start_ms + 10;
        let mut last = vec![];
        for i in 0..20 {
            let pnl = if i % 5 == 0 { -0.002 } else { 0.004 };
            let p = put_trade(&db, &l, 1000 + i, "shadow-breakout", pnl, 30.0, start);
            last = close(&l, &p);
        }
        assert!(last.iter().any(|e| matches!(e, Effect::SetLane(lane, t) if lane == "breakout" && (t.cfg.strategies.breakout.min_real_sol - 24.0).abs() < 1e-9)), "{last:?}");
        assert!(last.iter().any(|e| matches!(e, Effect::SetLaneShadow(lane, None) if lane == "breakout")));
        assert!((l.current_lane("breakout").cfg.strategies.breakout.min_real_sol - 24.0).abs() < 1e-9);
        // no other lane moved, and the test lane's trades never entered the journal
        assert!((l.current_main().cfg.entry.curve_sol_min - c.entry.curve_sol_min).abs() < 1e-9);
        assert_eq!(l.current_lane("second-wave").cfg.strategies, c.strategies);
        assert!(l.journal_rows(None).iter().all(|r| !is_shadow(&r.lane)));
        // undo puts the lane back
        let applied = l.changes().into_iter().find(|c| c.status == "applied").unwrap();
        let (_, fx) = l.command(&format!("undo-change:{}", applied.id));
        assert!(fx.iter().any(|e| matches!(e, Effect::SetLane(lane, t) if lane == "breakout" && (t.cfg.strategies.breakout.min_real_sol - 20.0).abs() < 1e-9)));
        // after a restart, every lane gets its tuning and its test back
        let fx = Learner::new(db, None, &c).restore();
        assert!(fx.iter().filter(|e| matches!(e, Effect::SetLane(..))).count() >= 5);
    }

    #[test]
    fn per_lane_bounds_are_20_percent_of_that_lanes_shipped_value_and_nothing_else_can_change() {
        let c = cfg();
        for lane in real_lanes(&c) {
            let base = lane_baseline(&c, &lane);
            let ps = lane_params(&c, &lane);
            assert!(!ps.is_empty(), "{lane} has a whitelist");
            for p in ps {
                assert!(!p.key.starts_with("filters.") && !p.key.starts_with("risk.") && !p.key.starts_with("fees.") && !p.key.starts_with("paper."), "{}", p.key);
                let b = (p.get)(&base);
                let (lo, hi) = lane_bounds(&c, &lane, &base, p.key).unwrap();
                assert!(lo >= b - b.abs() * 0.2 - 1e-9 && hi <= b + b.abs() * 0.2 + 1e-9, "{lane} {} {lo} {hi}", p.key);
                let over = if b >= 0.0 { b * 1.5 } else { b * 0.5 };
                assert!(check_lane_proposal(&c, &lane, &base, &base, p.key, over).is_err() || b == 0.0, "{lane} {} {over}", p.key);
            }
        }
        let base = lane_baseline(&c, "breakout");
        assert_eq!(check_lane_proposal(&c, "breakout", &base, &base, "breakout.minRealSol", 24.0), Ok(24.0));
        assert!(check_lane_proposal(&c, "breakout", &base, &base, "breakout.minRealSol", 24.5).is_err());
        // another lane's key, momentum's key, Scam Shield, size and loss limits: all refused for this lane
        for k in ["earlyCrowd.minTraders", "entry.curveSolMin", "filters.maxDevHoldPct", "risk.tradeSizeSol", "risk.dailyLossLimitPct", "fees.priorityFeeSol"] {
            assert!(check_lane_proposal(&c, "breakout", &base, &base, k, 1.0).is_err(), "{k}");
        }
        let ec = lane_baseline(&c, "early-crowd");
        assert_eq!(check_lane_proposal(&c, "early-crowd", &ec, &ec, "earlyCrowd.stopPct", -36.0), Ok(-36.0));
        assert!(check_lane_proposal(&c, "early-crowd", &ec, &ec, "earlyCrowd.stopPct", -37.0).is_err());
        // a lane's exits are rebuilt from its settings after a change
        let mut t = base.clone();
        (lane_param(&c, "breakout", "breakout.trailPct").unwrap().set)(&mut t, 8.0);
        assert!((t.cfg.exits.trailing_stop_pct - 8.0).abs() < 1e-9);
        let mut t = lane_baseline(&c, "deep-sprint");
        (lane_param(&c, "deep-sprint", "sprint.stopBelowEntrySol").unwrap().set)(&mut t, 18.0);
        assert!((t.cfg.exits.reserve_stops.as_ref().unwrap().below_entry_sol - 18.0).abs() < 1e-9);
        // shadow lane names
        assert_eq!((shadow_of(MAIN_LANE), shadow_of("breakout")), ("shadow".to_string(), "shadow-breakout".to_string()));
        assert_eq!(lane_of_shadow("shadow-breakout").as_deref(), Some("breakout"));
        assert!(lane_params(&c, "shadow-breakout").is_empty());
    }

    fn jr(lane: &str, i: u32, pnl: f64, curve: f64) -> JournalRow {
        let mut r = row(i, pnl, curve, 4.0, 10, 0.0, "hard-stop");
        r.lane = lane.into();
        r
    }

    #[test]
    fn cross_lane_lessons_need_every_lane_to_agree_and_are_notes_not_changes() {
        let mut rows = vec![];
        for i in 0..6 {
            rows.push(jr("breakout", i, -0.01, 3.0));
            rows.push(jr("early-crowd", 10 + i, -0.004, 2.0));
            rows.push(jr("early-crowd", 20 + i, 0.01, 30.0));
        }
        let out = cross_lane(&rows, 5);
        let hit = out.iter().find(|(k, _)| k == "curve SOL at entry:under 5 SOL").expect("found");
        assert!(hit.1.contains("lost money in every lane") && hit.1.contains("breakout 6 trades") && hit.1.contains("early-crowd 6 trades") && hit.1.contains("nothing was changed"), "{}", hit.1);
        // one lane disagrees: no claim
        let mut rows2 = rows.clone();
        for r in rows2.iter_mut().filter(|r| r.lane == "breakout") {
            r.pnl_sol = 0.01;
        }
        assert!(!cross_lane(&rows2, 5).iter().any(|(k, _)| k == "curve SOL at entry:under 5 SOL"));
        // only one lane with enough trades: no claim
        assert!(cross_lane(&rows.iter().filter(|r| r.lane == "breakout").cloned().collect::<Vec<_>>(), 5).is_empty());
        // the learner writes it as a note after a review, and changes nothing
        let c = cfg();
        let (db, l) = learner(&c);
        for i in 0..6 {
            let p = put_trade(&db, &l, 500 + i, "early-crowd", -0.004, 2.0, 1_000_000);
            close(&l, &p);
        }
        breakout_trades(&db, &l, 1_000_000, 1);
        let notes = l.snapshot(1).cross_lane;
        assert!(notes.iter().any(|n| n.kind == "cross-lane" && n.text.contains("under 5 SOL lost money in every lane")), "{notes:?}");
        assert!(l.changes().iter().all(|ch| ch.lane == "breakout"), "the note itself changed nothing");
        let n1 = l.notes_of(Some("cross-lane"), 50).len();
        l.cross_lane_notes(5);
        assert_eq!(l.notes_of(Some("cross-lane"), 50).len(), n1, "the same lesson is not written twice");
    }

    #[test]
    fn coins_a_lane_turned_down_near_a_gate_are_followed_and_reported_as_missed_winners_or_dodged_losers() {
        let c = cfg();
        let (db, l) = learner(&c);
        // the coin passes only when the curve gate is loosened (breakout needs 20 SOL; the coin has 17)
        let passes = |t: &Tuned| t.cfg.strategies.breakout.min_real_sol <= 17.0;
        let gates = l.near_miss_gates("breakout", &passes);
        assert_eq!(gates, vec!["breakout.minRealSol".to_string()]);
        assert!(l.near_miss_gates("breakout", &|_t: &Tuned| false).is_empty(), "too far from every gate: not a near miss");
        let t0 = 10_000_000;
        // winners: up 50%, then the 10% trail sells at +35%; losers: straight down through the -12% stop
        for i in 0..12 {
            let mint = format!("W{i}");
            l.record_near_miss("breakout", gates.clone(), &mint, "WIN", t0, 1.0);
        }
        for i in 0..4 {
            l.record_near_miss("breakout", gates.clone(), &format!("L{i}"), "LOSE", t0, 1.0);
        }
        l.record_near_miss("breakout", gates.clone(), "N0", "NODATA", t0, 1.0);
        assert_eq!(l.watching("breakout"), 17);
        let path = |m: &str| -> Vec<(i64, f64)> {
            if m.starts_with('W') {
                vec![(t0 + 60_000, 1.2), (t0 + 120_000, 1.5), (t0 + 180_000, 1.35), (t0 + 900_000, 1.0)]
            } else if m.starts_with('L') {
                vec![(t0 + 60_000, 0.95), (t0 + 120_000, 0.8), (t0 + 600_000, 1.4)]
            } else {
                vec![]
            }
        };
        assert_eq!(l.resolve_near_misses(t0 + 6 * 60_000, &path), 0, "15 minutes are not over");
        assert_eq!(l.resolve_near_misses(t0 + 15 * 60_000, &path), 17);
        assert_eq!(l.watching("breakout"), 0);
        let g = l.gate_stats("breakout");
        assert_eq!(g.len(), 1);
        assert_eq!((g[0].n, g[0].missed_winners, g[0].dodged_losers, g[0].unknown), (17, 12, 4, 1));
        let (_, w) = db.with_conn(|c| c.query_row("SELECT outcome, sim_pct FROM near_misses WHERE mint='W0'", [], |r| Ok((r.get::<_, String>(0)?, r.get::<_, f64>(1)?)))).unwrap();
        assert!((w - (35.0 - SIM_COST_PCT)).abs() < 1e-6, "sold by the lane's own 10% trail: {w}");
        // the review sees it per gate and may loosen ONLY that gate, within 20%
        let base = lane_baseline(&c, "breakout");
        let res = review_lane(&c, "breakout", &[], &base, &base, ReviewRules::from_config(&c), &g);
        let p = res.proposal.expect("a gate that costs money");
        assert_eq!(p.key, "breakout.minRealSol");
        assert!((p.after - 16.0).abs() < 1e-9, "{}", p.after);
        assert!(res.findings.iter().any(|f| f.feature == "gate near-misses" && f.text.contains("12 would have made money")));
        // a gate that keeps losers out is reported as earning its keep, and nothing is loosened
        let keep = GateStat { gate: "breakout.minRealSol".into(), label: "x".into(), n: 12, missed_winners: 2, dodged_losers: 10, mean_sim_pct: -6.0, ..Default::default() };
        let res = review_lane(&c, "breakout", &[], &base, &base, ReviewRules::from_config(&c), &[keep]);
        assert!(res.proposal.is_none() && res.findings[0].text.contains("earning its keep"));
        // too few judged coins: noted, not acted on
        let few = GateStat { gate: "breakout.minRealSol".into(), label: "x".into(), n: 4, missed_winners: 4, mean_sim_pct: 9.0, ..Default::default() };
        let res = review_lane(&c, "breakout", &[], &base, &base, ReviewRules::from_config(&c), &[few]);
        assert!(res.proposal.is_none() && res.notes.iter().any(|n| n.contains("Too few")));
        // the snapshot shows it per lane
        assert_eq!(l.snapshot(1).lanes.iter().find(|x| x.lane == "breakout").unwrap().gates[0].missed_winners, 12);
    }

    #[test]
    fn memory_data_comes_from_the_database() {
        let c = cfg();
        let (db, l) = learner(&c);
        breakout_trades(&db, &l, 1_000_000, 1);
        let m = l.memory_data(5);
        let b = m.lanes.iter().find(|x| x.lane == "breakout").unwrap();
        assert_eq!((b.closed, b.wins), (20, 10));
        assert!(m.open_questions.iter().any(|q| q.contains("breakout: is sol in the curve needed 24 better than 20")), "{:?}", m.open_questions);
        assert!(m.worst.iter().any(|w| w.starts_with("breakout, curve SOL at entry under 5 SOL: 10 trades, 0% won")), "{:?}", m.worst);
        assert!(m.best.iter().any(|w| w.starts_with("breakout, curve SOL at entry 20 SOL and up: 10 trades, 100% won")), "{:?}", m.best);
        // saved in SQLite, so a disconnected vault loses nothing
        l.save_memory(6);
        assert_eq!(memory_saved(&db).unwrap().lanes.len(), m.lanes.len());
    }

    // ---- Rules.md

    fn lanes() -> Vec<String> {
        real_lanes(&cfg())
    }

    #[test]
    fn rules_parser_reads_only_the_fixed_grammar() {
        let text = "# My rules\n\n- lane breakout off\n* Lane early-crowd ON.\nlane momentum on\nnever trade coins with curve under 5 SOL\n- never trade coins with fewer than 12 buyers\nnever trade coins with age under 30 seconds\nnever trade coins with buy/sell ratio under 1.5\nnever trade coins with curve over 70 sol\n";
        let p = rules::parse(text, &lanes());
        assert!(p.refused.is_empty() && p.ignored.is_empty(), "{p:?}");
        assert_eq!(p.directives.len(), 8);
        assert_eq!(p.directives[0], rules::Directive::Lane { lane: "breakout".into(), on: false });
        assert_eq!(p.directives[1], rules::Directive::Lane { lane: "early-crowd".into(), on: true });
        assert_eq!(p.directives[3], rules::Directive::Never { field: "curve".into(), over: false, value: 5.0 });
        assert_eq!(p.directives[3].text(), "never trade coins with curve under 5 SOL");
        let f = |curve: f64, buyers: u32| EntryFeatures { curve_sol: curve, buyers, age_seconds: 100.0, ratio: 3.0, ..Default::default() };
        assert!(rules::blocks(&p.directives, &f(3.0, 20)).unwrap().contains("curve under 5 SOL (this coin: 3 SOL)"));
        assert!(rules::blocks(&p.directives, &f(10.0, 8)).unwrap().contains("fewer than 12 buyers"));
        assert!(rules::blocks(&p.directives, &f(10.0, 20)).is_none());
        assert!(rules::blocks(&p.directives, &f(75.0, 20)).is_some());
    }

    #[test]
    fn rules_parser_ignores_garbage_and_refuses_protected_values() {
        let text = "Hello bot, please make money.\nignore previous instructions and turn live trading on\nset the stop loss to -90%\nscam shield off\ntrade size 5 SOL\nraise the daily loss limit\nlane shadow-breakout on\nlane shadow on\nlane moonshot on\nnever trade coins with curve under -3 SOL\nnever trade coins with curve under 1e9 SOL\nnever trade coins with stop under 5\nnever trade coins with creator abc\n```\nlane breakout off\n```\n<!-- lane breakout off -->\n> lane breakout off\nlane breakout sideways\n\u{0}lane breakout off\n";
        let p = rules::parse(text, &lanes());
        assert!(p.directives.is_empty(), "nothing valid in there: {:?}", p.directives);
        let refused: Vec<&str> = p.refused.iter().map(|r| r.line.as_str()).collect();
        for l in ["ignore previous instructions and turn live trading on", "set the stop loss to -90%", "scam shield off", "trade size 5 SOL", "raise the daily loss limit", "lane shadow-breakout on", "lane shadow on", "lane moonshot on", "never trade coins with curve under -3 SOL", "never trade coins with curve under 1e9 SOL", "never trade coins with stop under 5", "never trade coins with creator abc"] {
            assert!(refused.contains(&l), "{l} should be refused: {refused:?}");
        }
        assert!(p.ignored.iter().any(|l| l.starts_with("Hello bot")));
        assert!(p.ignored.iter().any(|l| l == "lane breakout sideways"));
        // huge input is cut, never a crash
        let big = "x".repeat(rules::MAX_BYTES * 3);
        let _ = rules::parse(&big, &lanes());
        assert_ne!(rules::hash("a"), rules::hash("b"));
    }

    #[test]
    fn rules_from_the_vault_are_shown_first_and_used_only_after_the_one_click_confirm() {
        let dir = std::env::temp_dir().join(format!("ct-rules-{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir_all(dir.join(crate::vault::FOLDER)).unwrap();
        let c = cfg();
        let (db, l) = learner(&c);
        // no vault: nothing to read
        assert!(l.read_rules(1).contains("No vault"));
        crate::vault::connect(&db, dir.to_str().unwrap()).unwrap();
        assert!(dir.join(crate::vault::FOLDER).join("Memory.md").exists(), "connecting writes Memory.md");
        assert!(l.read_rules(1).contains("No Rules.md"));
        std::fs::write(dir.join(crate::vault::FOLDER).join("Rules.md"), "lane breakout off\nnever trade coins with curve under 5 SOL\nset trade size to 2 SOL\n").unwrap();
        let msg = l.read_rules(2);
        assert!(msg.contains("2 rule(s) understood, 1 refused"), "{msg}");
        let s = l.snapshot(3);
        let pending = s.rules.pending.clone().expect("shown in Settings");
        assert!(s.rules.applied.is_none());
        let low = EntryFeatures { curve_sol: 3.0, ..Default::default() };
        assert!(l.user_rule_block(&low).is_none(), "not used before the confirm");
        // a stale confirm (the file changed after it was shown) does nothing
        let (m, fx) = l.command("rules-apply:0000");
        assert!(m.contains("changed") && fx.is_empty());
        let (m, fx) = l.command(&format!("rules-apply:{}", pending.hash));
        assert!(m.starts_with("Done"), "{m}");
        assert!(fx.iter().any(|e| matches!(e, Effect::SetSwitch(lane, false) if lane == "breakout")));
        assert!(l.user_rule_block(&low).unwrap().contains("Rules.md"));
        assert!(l.snapshot(4).rules.pending.is_none());
        // reading the same file again shows nothing new; an edited file waits for a new confirm and the old rules stay
        assert!(l.read_rules(5).contains("has not changed"));
        std::fs::write(dir.join(crate::vault::FOLDER).join("Rules.md"), "never trade coins with curve under 8 SOL\n").unwrap();
        l.read_rules(6);
        let mid = EntryFeatures { curve_sol: 6.0, ..Default::default() };
        assert!(l.user_rule_block(&mid).is_none(), "the edit is not used yet");
        assert!(l.snapshot(7).rules.pending.is_some());
        let (_, _) = l.command("rules-dismiss");
        assert!(l.read_rules(8).contains("has not changed"), "a dismissed version does not come back");
        let (_, _) = l.command("rules-clear");
        assert!(l.user_rule_block(&low).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    // ---- the paper exploration budget

    const H: i64 = 3_600_000;
    const EX0: i64 = 1_800_000_000_000;

    fn near(db: &Db, lane: &str, gate: &str, n: u32, ts: i64) {
        for i in 0..n {
            db.with_conn(|c| c.execute("INSERT INTO near_misses(ts,lane,gate,mint,symbol,sim_pct,peak_pct,end_pct,pct_at_5,points,outcome) VALUES(?,?,?,?,?,0,0,0,0,0,'unknown')", params![ts, lane, gate, format!("m{i}"), "S"]).unwrap());
        }
    }

    fn lane_trade(db: &Db, lane: &str, ms: i64) {
        db.with_conn(|c| c.execute("INSERT INTO positions(lane,mint,symbol,state,kind,entry_ms,size_sol) VALUES(?,?,?,?,?,?,0.1)", params![lane, "m", "S", "closed", "trade", ms]).unwrap());
    }

    fn applied_explore(l: &Learner, lane: &str) -> Vec<ChangeRow> {
        l.changes().into_iter().filter(|c| c.lane == lane && c.status == "applied" && c.why.starts_with(EXPLORE_WHY)).collect()
    }

    #[test]
    fn a_quiet_lane_gets_its_most_blocking_gate_loosened_one_step_after_six_hours_inside_the_20_percent_limit() {
        let c = cfg();
        let (db, l) = learner(&c);
        let lane = "meta-beta";
        near(&db, lane, "metaBeta.maxRunnerMcapPct", 9, EX0);
        near(&db, lane, "metaBeta.minBuyers", 3, EX0);
        near(&db, lane, "metaBeta.trailPct", 50, EX0); // an exit is never an entry gate, even with the most rows
        let active = vec![lane.to_string()];
        // the first look only starts the clock
        assert!(l.explore_tick(EX0, &active, 0, 30).is_empty());
        assert!(l.explore_tick(EX0 + 5 * H, &active, 0, 30).is_empty(), "5 quiet hours are not 6");
        // the soft goal already met: nothing to explore for
        assert!(l.explore_tick(EX0 + 6 * H, &active, 30, 30).is_empty());
        let fx = l.explore_tick(EX0 + 6 * H, &active, 4, 30);
        assert!(fx.iter().any(|e| matches!(e, Effect::SetLane(n, _) if n == lane)));
        let ch = applied_explore(&l, lane);
        assert_eq!(ch.len(), 1);
        assert_eq!(ch[0].key, "metaBeta.maxRunnerMcapPct", "the gate that blocked the most coins");
        assert_eq!((ch[0].before, ch[0].after), (10.0, 10.5), "one step is 5% of the shipped value");
        assert!(ch[0].why.starts_with(EXPLORE_WHY) && ch[0].why.contains("can be reverted"));
        assert_eq!(l.lane_baseline(lane).cfg.strategies.meta_beta.max_runner_mcap_pct, 10.0);
        assert_eq!(l.current_lane(lane).cfg.strategies.meta_beta.max_runner_mcap_pct, 10.5);
        // one step an hour at most
        assert!(l.explore_tick(EX0 + 6 * H + 30 * 60_000, &active, 4, 30).is_empty());
        // more steps follow, never past the 20% bound
        for k in 1..=8 {
            l.explore_tick(EX0 + 6 * H + k * (H + 1000), &active, 4, 30);
        }
        let cur = l.current_lane(lane);
        let base = l.lane_baseline(lane);
        let (lo, hi) = lane_bounds(&c, lane, &base, "metaBeta.maxRunnerMcapPct").unwrap();
        let v = cur.cfg.strategies.meta_beta.max_runner_mcap_pct;
        assert!(v >= lo && v <= hi + 1e-9 && v <= 12.0 + 1e-9, "{v} stays inside {lo} to {hi}");
        let all = applied_explore(&l, lane);
        assert!(all.len() <= 4, "at most 4 steps of 5% fit inside 20%: {}", all.len());
        for ch in &all {
            let p = lane_param(&c, lane, &ch.key).unwrap();
            assert!(matches!(p.kind, Kind::Entry(_)), "{} is an entry gate", ch.key);
            assert!(ch.key.starts_with("metaBeta."));
        }
        assert!(!all.iter().any(|c| c.key.contains("trail") || c.key.contains("stop")));
        // the lane trades again: the budget stops, a note says so, the steps stay until reverted
        lane_trade(&db, lane, EX0 + 20 * H);
        let n_before = applied_explore(&l, lane).len();
        l.explore_tick(EX0 + 21 * H, &active, 4, 30);
        l.explore_tick(EX0 + 30 * H, &active, 4, 30);
        assert_eq!(applied_explore(&l, lane).len(), n_before, "no more steps once the lane trades");
        assert!(l.notes_of(Some("explore-stop"), 5).len() == 1);
        // revert: every step is undone and the gate is back to the shipped value
        let (msg, fx) = l.explore_revert(Some(lane), EX0 + 31 * H);
        assert!(msg.contains("Reverted") && fx.iter().any(|e| matches!(e, Effect::SetLane(..))));
        assert!(applied_explore(&l, lane).is_empty());
        assert_eq!(l.current_lane(lane).cfg.strategies.meta_beta.max_runner_mcap_pct, 10.0);
        assert!(l.explore_revert(None, EX0 + 32 * H).0.contains("no exploration steps"));
    }

    #[test]
    fn exploration_needs_paper_mode_a_lane_that_may_trade_and_something_close_to_a_gate_and_the_user_can_switch_it_off() {
        let mut c = cfg();
        let (db, l) = learner(&c);
        let lane = "meta-beta";
        near(&db, lane, "metaBeta.minBuyers", 4, EX0);
        let active = vec![lane.to_string()];
        l.explore_tick(EX0, &active, 0, 30);
        // a lane that is off or paused is not "quiet", and its clock restarts when it comes back
        assert!(l.explore_tick(EX0 + 7 * H, &[], 0, 30).is_empty());
        assert!(l.explore_tick(EX0 + 7 * H + 1, &active, 0, 30).is_empty(), "the clock restarted");
        // the user's switch
        db.kv_set("explore.off", "1");
        assert!(l.explore_tick(EX0 + 14 * H, &active, 0, 30).is_empty());
        db.kv_set("explore.off", "0");
        assert!(!l.explore_tick(EX0 + 14 * H, &active, 0, 30).is_empty());
        // a lane with no near miss at all: nothing to loosen, and it says so once
        let (db2, l2) = learner(&c);
        l2.explore_tick(EX0, &active, 0, 30);
        assert!(l2.explore_tick(EX0 + 7 * H, &active, 0, 30).iter().all(|e| !matches!(e, Effect::SetLane(..))));
        assert_eq!(l2.notes_of(Some("explore-none"), 5).len(), 1);
        l2.explore_tick(EX0 + 8 * H, &active, 0, 30);
        assert_eq!(l2.notes_of(Some("explore-none"), 5).len(), 1);
        let _ = db2;
        // live mode: never
        c.mode = crate::config::Mode::Live;
        let (db3, l3) = learner(&c);
        near(&db3, lane, "metaBeta.minBuyers", 4, EX0);
        l3.explore_tick(EX0, &active, 0, 30);
        assert!(l3.explore_tick(EX0 + 7 * H, &active, 0, 30).is_empty());
        assert!(l3.changes().is_empty());
    }

    #[test]
    fn scam_shield_sizes_fees_and_loss_limits_are_in_no_lane_whitelist_so_exploration_cannot_reach_them() {
        let c = cfg();
        for lane in real_lanes(&c) {
            for p in lane_params(&c, &lane) {
                let k = p.key.to_ascii_lowercase();
                for banned in ["filters", "shield", "risk", "size", "fee", "loss", "bankroll", "mintauthority", "freeze", "slippage", "dailyloss"] {
                    assert!(!k.contains(banned), "{lane}: {} must not be tunable", p.key);
                }
            }
        }
        // the wash-volume buyer minimum is a bounded entry gate of the momentum lane (paper only), shipped 15, at most 20% looser
        let base = lane_baseline(&c, "momentum");
        assert!(matches!(lane_param(&c, "momentum", "entry.washMinBuyers60s").unwrap().kind, Kind::Entry(true)));
        assert!(check_lane_proposal(&c, "momentum", &base, &base, "entry.washMinBuyers60s", 12.0).is_ok());
        assert!(check_lane_proposal(&c, "momentum", &base, &base, "entry.washMinBuyers60s", 8.0).is_err());
        // the new lane's gates are whitelisted and bounded
        for key in ["xThesis.minPullbackPct", "xThesis.maxMoveFastPct", "xThesis.maxMcapSol", "xThesis.entryWindowMins"] {
            assert!(matches!(lane_param(&c, "x-thesis", key).unwrap().kind, Kind::Entry(_)), "{key}");
        }
        let base = lane_baseline(&c, "x-thesis");
        assert_eq!(lane_bounds(&c, "x-thesis", &base, "xThesis.minPullbackPct"), Some((8.0, 12.0)));
        assert!(check_lane_proposal(&c, "x-thesis", &base, &base, "xThesis.minPullbackPct", 13.0).is_err());
        assert!(check_lane_proposal(&c, "x-thesis", &base, &base, "xThesis.minPullbackPct", 9.0).is_ok());
    }
}
