//! Learning mode (paper curriculum). PAPER ONLY: in live mode nothing here is active.
//!
//! The bot makes too few trades on the real market to learn anything, so in paper mode it starts loose and tightens as it learns:
//!
//! 1. A strictness dial (0 to 1, starts at 0.3). Every SOFT entry gate of every lane is moved between a per-gate loose bound and its
//!    shipped value (`apply_dial`). Scam Shield, size, fees and loss limits are not entry gates and are never touched.
//! 2. Every entry of every lane, judged by one standard exit (see `labels`, so results of different exits are never mixed), and a
//!    sample of rejected coins judged the same way, update an online logistic regression (L2, SGD, standardised features with running mean and
//!    variance) plus per-feature bucket win-rate counters. Memory is O(features): the model is a few kilobytes.
//! 3. After every `refitEvery` closed trades the stored feature rows are STREAMED from SQLite in time order (never loaded all at once):
//!    the first part trains a fresh model, the newest part is the holdout. The holdout gives the AUC and, with a paired bootstrap, the
//!    expectancy gain of filtering by the learned score. The dial goes up only when the lower end of that range is above 0, and goes
//!    down when the filter hurts or the market is cold. Every change is logged with an undo.
//! 4. All state (weights, scalers, counters, the dial, the change history) lives in SQLite and is loaded on start (kilobytes only).

use crate::config::{Config, LearningModeCfg};
use crate::curve::Rng;
use crate::db::Db;
use crate::learning::{lane_params, Kind, Tuned};
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

pub const NF: usize = 35;
pub const NB: usize = 8;
pub const FEATURE_VERSION: u32 = 2;
const HIST_BINS: usize = 200;
/// Most rows one refit looks at (the newest ones).
pub const REFIT_WINDOW: i64 = 20_000;

pub const NAMES: [&str; NF] = [
    "score", "buyers", "buys", "sells", "ratio", "curve_sol", "age_secs", "mcap_sol", "progress_pct", "trades_per_min", "flow_60", "flow_300", "price_over_launch", "drop_from_peak", "top_holder_pct", "holder_known",
    "insiders_pct", "sig_blocks", "sig_warns", "x_score", "x_known", "mode_hot", "mode_cold", "launch_boost", "telegram", "socials", "init_mcap", "deployer_tier", "creator_launches_1h", "thesis_boost", "buyers_life", "holder_sampled",
    "launch_group_pct", "launch_known", "volume_growth",
];

pub const LABELS: [&str; NF] = [
    "overall score", "buyers while watched", "buy trades", "sell trades", "buy to sell ratio", "SOL in the curve", "coin age", "market cap", "curve progress", "trading speed", "net buying in the last minute", "net buying in the last 5 minutes",
    "price against the launch price", "drop from the peak", "biggest holder share", "holder data being known", "insider share", "blocking warning signals", "warning signals", "X community score", "X data being known", "a hot market",
    "a cold market", "launch metadata boost", "a Telegram link", "number of social links", "starting market cap", "creator track record", "creator other launches", "a followed account naming the coin", "buyers over its life", "the heavy holder check",
    "supply held by the launch-block buyers", "launch data being known", "buying picking up over the last minute",
];

/// Extra numbers kept with a trade's entry features (the shared part of the compact feature vector). All cheap to measure.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct ExtraFeatures {
    pub progress_pct: f64,
    pub trades_per_min: f64,
    pub net_flow_60: f64,
    pub net_flow_300: f64,
    pub price_over_launch: f64,
    pub drop_from_peak_pct: f64,
    pub top_holder_pct: Option<f64>,
    pub insiders_pct: Option<f64>,
    pub sig_blocks: u32,
    pub sig_warns: u32,
    pub x_score: Option<f64>,
    pub buyers_life: u32,
    pub holder_sampled: bool,
    /// The soft rule that would have kept the main lanes out (explorer entries only).
    pub soft_block: String,
    /// Supply still held by the wallets that bought in the launch block, percent. None when the coin was not seen from its start.
    pub launch_group_pct: Option<f64>,
    /// ln of the SOL bought in the last minute over the minute before (0 = flat, above 0 = picking up).
    pub volume_growth: f64,
}

/// The two numbers that need the coin's trades: the launch group and whether buying is picking up. Filled in one place for every
/// entry and every rejected coin, so the model sees them the same way.
pub fn trade_features(e: &mut ExtraFeatures, trades: &[crate::pump::Trade], creator: &str, now_ms: i64) {
    let bought = |from: i64, to: i64| trades.iter().filter(|t| t.is_buy && t.recv_ms > from && t.recv_ms <= to).map(|t| t.sol).sum::<f64>();
    e.volume_growth = ((bought(now_ms - 60_000, now_ms) + 0.5) / (bought(now_ms - 120_000, now_ms - 60_000) + 0.5)).ln();
    e.launch_group_pct = None;
    let Some(first) = trades.iter().min_by_key(|t| (t.slot, t.recv_ms)) else { return };
    // seen from about its start: the curve held next to nothing before the first trade we have
    if first.real_sol - if first.is_buy { first.sol } else { -first.sol } > 3.0 {
        return;
    }
    let curve = trades.iter().max_by_key(|t| (t.slot, t.recv_ms)).map(|t| crate::curve::Curve { v_sol: t.v_sol, v_tokens: t.v_tokens, real_sol: t.real_sol });
    let x = crate::shield::launch::launch_exposure(trades, creator, Some(first.slot), curve);
    e.launch_group_pct = x.known.then_some(x.supply_pct);
}

/// The cheap curve-stage, flow and buyer numbers of a coin from its lifecycle (the part of the feature vector every lane can have).
pub fn extras_from_life(ls: &crate::rpc::LifeLight, launch_price: f64, age_ms: i64) -> ExtraFeatures {
    ExtraFeatures {
        progress_pct: ls.real_sol / crate::curve::GRADUATION_REAL_SOL * 100.0,
        trades_per_min: ls.trades as f64 / (age_ms as f64 / 60_000.0).max(1.0 / 6.0),
        net_flow_60: ls.flow60,
        net_flow_300: ls.flow300,
        price_over_launch: if launch_price > 0.0 { ls.last_price / launch_price } else { 0.0 },
        drop_from_peak_pct: if ls.peak_price > 0.0 && ls.last_price > 0.0 { ((1.0 - ls.last_price / ls.peak_price) * 100.0).max(0.0) } else { 0.0 },
        buyers_life: ls.unique_buyers as u32,
        ..Default::default()
    }
}

fn sgn_ln(x: f64) -> f64 {
    x.signum() * x.abs().ln_1p()
}

fn tier_num(t: &str) -> f64 {
    let t = t.to_ascii_lowercase();
    if t.starts_with("proven") {
        3.0
    } else if t.starts_with("good") {
        2.0
    } else if t.starts_with("neutral") {
        1.0
    } else {
        0.0
    }
}

/// The fixed-order feature vector of an entry (version `FEATURE_VERSION`). Counts and sizes go through ln(1+x) so one huge value
/// cannot dominate the standardised scale.
pub fn vectorize(f: &crate::learning::EntryFeatures) -> [f32; NF] {
    let e = &f.extra;
    let b = |x: bool| if x { 1.0 } else { 0.0 };
    let v: [f64; NF] = [
        f.score,
        (f.buyers as f64).ln_1p(),
        (f.buys as f64).ln_1p(),
        (f.sells as f64).ln_1p(),
        f.ratio.clamp(0.0, 20.0),
        f.curve_sol,
        f.age_seconds.max(0.0).ln_1p(),
        f.mcap_sol.max(0.0).ln_1p(),
        e.progress_pct,
        e.trades_per_min.max(0.0).ln_1p(),
        sgn_ln(e.net_flow_60),
        sgn_ln(e.net_flow_300),
        e.price_over_launch.max(0.0).ln_1p(),
        e.drop_from_peak_pct.clamp(0.0, 100.0),
        e.top_holder_pct.unwrap_or(0.0),
        b(e.top_holder_pct.is_some()),
        e.insiders_pct.unwrap_or(0.0),
        e.sig_blocks as f64,
        e.sig_warns as f64,
        e.x_score.or(f.x_community.as_ref().map(|x| x.score)).unwrap_or(0.0),
        b(e.x_score.is_some() || f.x_community.is_some()),
        b(f.market_mode == "hot"),
        b(f.market_mode == "cold"),
        f.launch_boost,
        b(f.telegram),
        f.socials as f64,
        f.init_mcap_sol.max(0.0).ln_1p(),
        tier_num(&f.deployer_tier),
        (f.creator_launches_1h as f64).ln_1p(),
        f.thesis_boost,
        (e.buyers_life as f64).ln_1p(),
        b(e.holder_sampled),
        e.launch_group_pct.unwrap_or(0.0).clamp(0.0, 100.0),
        b(e.launch_group_pct.is_some()),
        e.volume_growth.clamp(-5.0, 5.0),
    ];
    let mut out = [0f32; NF];
    for (o, x) in out.iter_mut().zip(v.iter()) {
        *o = if x.is_finite() { *x as f32 } else { 0.0 };
    }
    out
}

fn sigmoid(x: f64) -> f64 {
    1.0 / (1.0 + (-x.clamp(-30.0, 30.0)).exp())
}

fn bucket_of(z: f64) -> usize {
    const EDGES: [f64; NB - 1] = [-1.5, -1.0, -0.5, 0.0, 0.5, 1.0, 1.5];
    EDGES.iter().position(|e| z < *e).unwrap_or(NB - 1)
}

/// The z value at the lower edge of bucket `k` (k from 1).
fn edge_z(k: usize) -> f64 {
    [-1.5, -1.0, -0.5, 0.0, 0.5, 1.0, 1.5][k.clamp(1, NB - 1) - 1]
}

/// Online L2-regularised logistic regression with running standardisation, plus bucket counters. Constant memory.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OnlineModel {
    pub v: u32,
    pub n: u64,
    mean: Vec<f64>,
    m2: Vec<f64>,
    w: Vec<f64>,
    b: f64,
    pub wins: u64,
    pub ret_sum: f64,
    /// Flat (feature, bucket, [count, wins, return sum]).
    bk: Vec<f64>,
    pub l2: f64,
}

impl Default for OnlineModel {
    fn default() -> Self {
        OnlineModel { v: FEATURE_VERSION, n: 0, mean: vec![0.0; NF], m2: vec![0.0; NF], w: vec![0.0; NF], b: 0.0, wins: 0, ret_sum: 0.0, bk: vec![0.0; NF * NB * 3], l2: 1e-3 }
    }
}

impl OnlineModel {
    pub fn std(&self, i: usize) -> f64 {
        if self.n < 2 {
            1.0
        } else {
            (self.m2[i] / self.n as f64).sqrt().max(1e-6)
        }
    }

    pub fn z(&self, x: &[f32; NF]) -> [f64; NF] {
        let mut z = [0f64; NF];
        for i in 0..NF {
            z[i] = ((x[i] as f64 - self.mean[i]) / self.std(i)).clamp(-5.0, 5.0);
        }
        z
    }

    /// Win probability of an entry. 0.5 before anything was learned.
    pub fn predict(&self, x: &[f32; NF]) -> f64 {
        if self.n < 2 {
            return 0.5;
        }
        let z = self.z(x);
        sigmoid(self.b + (0..NF).map(|i| self.w[i] * z[i]).sum::<f64>())
    }

    /// One closed trade: `win` is net profit above zero, `ret` the net return on the size.
    pub fn update(&mut self, x: &[f32; NF], win: bool, ret: f64) {
        self.n += 1;
        let n = self.n as f64;
        for i in 0..NF {
            let xi = x[i] as f64;
            let d = xi - self.mean[i];
            self.mean[i] += d / n;
            self.m2[i] += d * (xi - self.mean[i]);
        }
        let z = self.z(x);
        let y = if win { 1.0 } else { 0.0 };
        let p = sigmoid(self.b + (0..NF).map(|i| self.w[i] * z[i]).sum::<f64>());
        let err = p - y;
        let lr = (0.2 / (1.0 + n / 20.0).sqrt()).max(0.01);
        for i in 0..NF {
            self.w[i] -= lr * (err * z[i] + self.l2 * self.w[i]);
        }
        self.b -= lr * err;
        if win {
            self.wins += 1;
        }
        self.ret_sum += ret;
        for i in 0..NF {
            let k = (i * NB + bucket_of(z[i])) * 3;
            self.bk[k] += 1.0;
            self.bk[k + 1] += y;
            self.bk[k + 2] += ret;
        }
    }

    pub fn weights(&self) -> &[f64] {
        &self.w
    }

    pub fn base_rate(&self) -> f64 {
        if self.n == 0 { 0.0 } else { self.wins as f64 / self.n as f64 }
    }

    fn bucket(&self, i: usize, k: usize) -> (f64, f64, f64) {
        let o = (i * NB + k) * 3;
        (self.bk[o], self.bk[o + 1], self.bk[o + 2])
    }

    /// Win rate above and below a z cut for one feature: (n high, win rate high, n low, win rate low).
    fn split(&self, i: usize, cut: usize) -> (f64, f64, f64, f64) {
        let (mut nh, mut wh, mut nl, mut wl) = (0.0, 0.0, 0.0, 0.0);
        for k in 0..NB {
            let (n, w, _) = self.bucket(i, k);
            if k >= cut {
                nh += n;
                wh += w;
            } else {
                nl += n;
                wl += w;
            }
        }
        (nh, if nh > 0.0 { wh / nh } else { 0.0 }, nl, if nl > 0.0 { wl / nl } else { 0.0 })
    }
}

/// Area under the ROC curve (ties share rank). None when one class is missing.
pub fn auc(scores: &[f64], wins: &[bool]) -> Option<f64> {
    let n = scores.len();
    let pos = wins.iter().filter(|w| **w).count();
    if n < 2 || pos == 0 || pos == n {
        return None;
    }
    let mut idx: Vec<usize> = (0..n).collect();
    idx.sort_by(|a, b| scores[*a].partial_cmp(&scores[*b]).unwrap_or(std::cmp::Ordering::Equal));
    let mut rank_sum = 0.0;
    let mut i = 0;
    while i < n {
        let mut j = i;
        while j + 1 < n && scores[idx[j + 1]] == scores[idx[i]] {
            j += 1;
        }
        let avg = (i + j) as f64 / 2.0 + 1.0;
        for k in i..=j {
            if wins[idx[k]] {
                rank_sum += avg;
            }
        }
        i = j + 1;
    }
    let neg = (n - pos) as f64;
    Some((rank_sum - pos as f64 * (pos as f64 + 1.0) / 2.0) / (pos as f64 * neg))
}

// ============================================================================ hard safety checks

/// The Scam Shield codes that stop the explorer too. Everything else Scam Shield can block on (holder concentration, creator share,
/// missing socials or metadata, a copycat name, the funder record, a bundle by payers) is a SOFT rule: the explorer may buy past it, and
/// the coin's soft reason is stored with the trade so the model can learn whether the rule helps.
pub const HARD_CODES: [&str; 18] = [
    "MINT_AUTHORITY", "FREEZE_AUTHORITY", "TRANSFER_HOOK", "PERMANENT_DELEGATE", "TRANSFER_FEE", "CLOSE_AUTHORITY",
    "RUGCHECK_RUGGED", "RUGCHECK_DANGER", "CREATOR_BLACKLISTED", "MAYHEM_MODE", "NON_SOL_QUOTE", "BUNDLE_BURST", "BUNDLE_SUPPLY",
    "DEV_SNIPE", "LAUNCH_SLOT_PULL", "LAUNCH_SLOT_SINGLE", "LAUNCH_GROUP_SUPPLY",
    // the mint account could not be read: the authorities are unknown, which counts as not safe
    "UNDECIDED_MINT_ACCOUNT",
];

pub fn is_hard_code(code: &str) -> bool {
    HARD_CODES.contains(&code)
}

// ============================================================================ the dial

/// Value of a gate at strictness `s`: `loose` at 0, `shipped` at 1.
pub fn interp(loose: f64, shipped: f64, s: f64) -> f64 {
    let s = s.clamp(0.0, 1.0);
    loose + (shipped - loose) * s
}

/// The loose bound of one gate: the configured one (only when it really is looser than the shipped value), else `loose_factor` of the
/// shipped value away.
pub fn loose_bound(lm: &LearningModeCfg, key: &str, shipped: f64, lower_loosens: bool, integer: bool) -> f64 {
    let derived = if lower_loosens { shipped - shipped.abs() * lm.loose_factor } else { shipped + shipped.abs() * lm.loose_factor };
    let v = match lm.loose_bounds.get(key) {
        Some(c) => *c,
        None => derived,
    };
    let v = if lower_loosens { v.min(shipped) } else { v.max(shipped) };
    if integer {
        if lower_loosens { v.floor().max(if shipped >= 1.0 { 1.0 } else { 0.0 }) } else { v.ceil() }
    } else {
        v
    }
}

/// Move every soft entry gate of `lane` to its dial value. Only `Kind::Entry` gates of the lane's own whitelist are touched, and a
/// value that would make the config invalid is left as it was. Returns how many gates moved.
pub fn apply_dial(lm: &LearningModeCfg, s: f64, cfg: &Config, lane: &str, t: &mut Tuned) -> usize {
    if s >= 1.0 {
        return 0;
    }
    let mut moved = 0;
    for p in lane_params(cfg, lane) {
        let Kind::Entry(lower) = p.kind else { continue };
        let shipped = (p.get)(t);
        let loose = loose_bound(lm, p.key, shipped, lower, p.integer);
        let mut v = interp(loose, shipped, s);
        if p.integer {
            v = if lower { v.ceil() } else { v.floor() };
        } else {
            v = (v * 1000.0).round() / 1000.0;
        }
        // never tighter than shipped, never past the loose bound
        v = if lower { v.min(shipped).max(loose.min(shipped)) } else { v.max(shipped).min(loose.max(shipped)) };
        if (v - shipped).abs() < 1e-12 {
            continue;
        }
        let mut t2 = t.clone();
        (p.set)(&mut t2, v);
        if crate::learning::valid_for(crate::learning::family(cfg, lane), &t2).is_ok() {
            *t = t2;
            moved += 1;
        }
    }
    moved
}

// ============================================================================ stored rows and state

pub fn init(db: &Db) {
    db.with_conn(|c| {
        let _ = c.execute_batch(
            "CREATE TABLE IF NOT EXISTS lm_samples(position_id INTEGER PRIMARY KEY, ts INTEGER NOT NULL, lane TEXT NOT NULL, mode TEXT, x BLOB NOT NULL, y INTEGER, ret REAL, closed_ts INTEGER);
             CREATE INDEX IF NOT EXISTS lm_samples_closed ON lm_samples(closed_ts) WHERE y IS NOT NULL;
             CREATE INDEX IF NOT EXISTS lm_samples_ts ON lm_samples(ts);
             CREATE TABLE IF NOT EXISTS lm_changes(id INTEGER PRIMARY KEY AUTOINCREMENT, ts INTEGER NOT NULL, kind TEXT NOT NULL, before REAL, after REAL, why TEXT, evidence TEXT, status TEXT NOT NULL DEFAULT 'applied');",
        );
        // rows with an older feature list carry labels from mixed lane exits: they are not used again
        let _ = c.execute("DELETE FROM lm_samples WHERE length(x) != ?", params![(NF * 4) as i64]);
    });
}

fn x_to_blob(x: &[f32; NF]) -> Vec<u8> {
    x.iter().flat_map(|f| f.to_le_bytes()).collect()
}

fn blob_to_x(b: &[u8]) -> Option<[f32; NF]> {
    if b.len() != NF * 4 {
        return None;
    }
    let mut x = [0f32; NF];
    for (i, c) in b.chunks_exact(4).enumerate() {
        x[i] = f32::from_le_bytes([c[0], c[1], c[2], c[3]]);
    }
    Some(x)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct State {
    strictness: f64,
    on: bool,
    /// Closed trades counted since the last refit.
    since_refit: u32,
    /// Refits that may not move the dial after an undo.
    freeze_refits: u32,
    /// Is the learned score filter on (validated on the holdout at the current strictness).
    filter_on: bool,
    /// Cut-off of the learned score at the current strictness.
    tau: f64,
    /// Histogram of the training scores (for the cut-off).
    hist: Vec<u32>,
    refits: u32,
    started_ms: i64,
}

impl State {
    fn fresh(lm: &LearningModeCfg, now: i64) -> State {
        State { strictness: lm.start_strictness, on: lm.enabled, since_refit: 0, freeze_refits: 0, filter_on: false, tau: 0.0, hist: vec![0; HIST_BINS], refits: 0, started_ms: now }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct RefitReport {
    pub ts: i64,
    pub rows: u32,
    pub train: u32,
    pub holdout: u32,
    pub auc: Option<f64>,
    pub base_win_pct: f64,
    /// Mean return of the holdout, and what the learned filter would have changed at the current and the next strictness (percent points).
    pub holdout_mean_pct: f64,
    pub gain_now_pct: Option<f64>,
    pub gain_now_low_pct: Option<f64>,
    pub gain_next_pct: Option<f64>,
    pub gain_next_low_pct: Option<f64>,
    pub decision: String,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ChangeView {
    pub id: i64,
    pub ts: i64,
    pub kind: String,
    pub before: f64,
    pub after: f64,
    pub why: String,
    pub status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct FeatureView {
    pub label: String,
    pub up: bool,
    pub text: String,
    pub strength: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DayView {
    pub day: String,
    pub learning: u32,
    pub main: u32,
}

/// What the dashboard's "Learning stage" card shows.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct CurriculumView {
    pub ts: i64,
    pub enabled: bool,
    /// Off in live mode, whatever the switch says.
    pub active: bool,
    pub strictness: f64,
    pub start_strictness: f64,
    pub trades_collected: u32,
    pub trades_today: u32,
    pub cap_per_hour: u32,
    pub last_hour: u32,
    pub explorer_pnl_sol: f64,
    pub explorer_win_pct: f64,
    pub model_n: u32,
    pub auc: Option<f64>,
    pub filter_on: bool,
    pub refits: u32,
    pub next_refit_in: u32,
    pub top: Vec<FeatureView>,
    pub next_step: String,
    pub last_refit: Option<RefitReport>,
    pub per_day: Vec<DayView>,
    pub changes: Vec<ChangeView>,
    /// The numbers Settings > Advanced shows and saves.
    pub settings: SettingsView,
    pub demo: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct SettingsView {
    pub start_strictness: f64,
    pub refit_every: u32,
    pub loose_factor: f64,
    pub cap_per_hour: u32,
    /// One `gate=value` per line.
    pub loose_bounds: String,
    pub explorer_size_sol: f64,
}

#[derive(Default)]
struct Inner {
    model: OnlineModel,
    state: Option<State>,
}

pub struct Curriculum {
    db: Arc<Db>,
    live: bool,
    cfg: Mutex<LearningModeCfg>,
    inner: Mutex<Inner>,
    /// The dial or the switch moved: the trader must rebuild the lanes' settings.
    dirty: AtomicBool,
    refitting: AtomicBool,
    market_cold: AtomicBool,
    seed: AtomicU64,
}

impl Curriculum {
    /// Loads the small model state from SQLite (kilobytes). Never reads trade rows.
    pub fn new(db: Arc<Db>, base: &Config) -> Curriculum {
        init(&db);
        let mut lm = base.learning_mode.clone();
        if let Some(o) = db.kv_get("lm.settings").and_then(|j| serde_json::from_str::<LearningModeCfg>(&j).ok()) {
            if o.check().is_ok() {
                lm = o;
            }
        }
        let now = crate::rpc::now_ms();
        let model = db.kv_get("lm.model").and_then(|j| serde_json::from_str::<OnlineModel>(&j).ok()).filter(|m| m.v == FEATURE_VERSION).unwrap_or_default();
        let mut state = db.kv_get("lm.state").and_then(|j| serde_json::from_str::<State>(&j).ok()).filter(|s| s.hist.len() == HIST_BINS).unwrap_or_else(|| State::fresh(&lm, now));
        if model.n == 0 {
            // no usable model (first run, or the feature list changed): the filter has to prove itself again
            (state.filter_on, state.tau, state.hist, state.since_refit) = (false, 0.0, vec![0; HIST_BINS], 0);
        }
        Curriculum { db, live: base.mode == crate::config::Mode::Live, cfg: Mutex::new(lm), inner: Mutex::new(Inner { model, state: Some(state) }), dirty: AtomicBool::new(false), refitting: AtomicBool::new(false), market_cold: AtomicBool::new(false), seed: AtomicU64::new(now as u64 ^ 0x9E37_79B9) }
    }

    pub fn cfg(&self) -> LearningModeCfg {
        self.cfg.lock().unwrap().clone()
    }

    pub fn explorer_style(&self) -> String {
        self.cfg.lock().unwrap().explorer.style.clone()
    }

    fn st<R>(&self, f: impl FnOnce(&mut State, &mut OnlineModel) -> R) -> R {
        let mut g = self.inner.lock().unwrap();
        let Inner { model, state } = &mut *g;
        f(state.as_mut().unwrap(), model)
    }

    pub fn enabled(&self) -> bool {
        self.st(|s, _| s.on)
    }

    /// Learning mode runs only in paper mode and only while its switch is on.
    pub fn active(&self) -> bool {
        !self.live && self.enabled()
    }

    /// The dial in force (1.0 when learning mode is not active: shipped values).
    pub fn strictness(&self) -> f64 {
        if !self.active() {
            1.0
        } else {
            self.st(|s, _| s.strictness)
        }
    }

    pub fn take_dirty(&self) -> bool {
        self.dirty.swap(false, Ordering::AcqRel)
    }

    pub fn set_market_cold(&self, cold: bool) {
        self.market_cold.store(cold, Ordering::Relaxed);
    }

    fn save_state(&self) {
        let (s, m) = self.st(|s, m| (serde_json::to_string(s).unwrap_or_default(), serde_json::to_string(m).unwrap_or_default()));
        self.db.kv_set("lm.state", &s);
        self.db.kv_set("lm.model", &m);
    }

    fn note(&self, now: i64, kind: &str, text: &str) {
        self.db.with_conn(|c| {
            let _ = c.execute("INSERT INTO learning_notes(ts,kind,text,source_url,mint) VALUES(?,?,?,?,?)", params![now, kind, text, "", ""]);
        });
    }

    fn log_change(&self, now: i64, kind: &str, before: f64, after: f64, why: &str, evidence: &str) -> i64 {
        self.db.with_conn(|c| {
            let _ = c.execute("INSERT INTO lm_changes(ts,kind,before,after,why,evidence,status) VALUES(?,?,?,?,?,?, 'applied')", params![now, kind, before, after, why, evidence]);
            c.last_insert_rowid()
        })
    }

    /// The soft entry gates of one lane at the current dial (applied on top of the lane's learned tuning).
    pub fn overlay(&self, cfg: &Config, lane: &str, t: &mut Tuned) {
        if !self.active() {
            return;
        }
        let s = self.strictness();
        let lm = self.cfg();
        apply_dial(&lm, s, cfg, lane, t);
    }

    /// A random entry age for the explorer in [min, max] ms, drawn once per coin.
    pub fn draw_entry_ms(&self) -> i64 {
        let e = self.cfg().explorer;
        let s = self.seed.fetch_add(0x9E37_79B9_7F4A_7C15, Ordering::Relaxed);
        let mut r = Rng::new(s ^ crate::rpc::now_ms() as u64);
        let (lo, hi) = (e.min_entry_secs as f64 * 1000.0, e.max_entry_secs as f64 * 1000.0);
        (lo + r.f64() * (hi - lo)) as i64
    }

    /// Entries the explorer made in the last hour.
    pub fn explorer_last_hour(&self, now: i64) -> u32 {
        let style = self.explorer_style();
        self.db.with_conn(|c| c.query_row("SELECT COUNT(*) FROM positions WHERE lane=? AND entry_ms>=? AND kind='trade'", params![style, now - 3_600_000], |r| r.get::<_, i64>(0)).unwrap_or(0).max(0) as u32)
    }

    /// May the explorer take one more trade? (the hourly cap, counted from SQLite so it survives a restart)
    pub fn explorer_room(&self, now: i64) -> bool {
        self.active() && self.explorer_last_hour(now) < self.cfg().explorer.cap_per_hour
    }

    /// Should this entry get the heavy holder reads? A deterministic share of entries (by the coin's address) does.
    pub fn sample_holders(&self, mint: &str) -> bool {
        let pct = self.cfg().explorer.holder_sample_pct;
        let h = mint.bytes().fold(1469598103934665603u64, |a, b| (a ^ b as u64).wrapping_mul(1099511628211));
        (h % 10_000) as f64 / 100.0 < pct
    }

    // ---------------------------------------------------------------- the learned score filter

    /// A learned-score block for an entry of a lane other than the explorer, or None. Only active once the holdout showed it helps.
    pub fn gate(&self, lane: &str, x: &[f32; NF]) -> Option<String> {
        if !self.active() || lane == self.explorer_style() {
            return None;
        }
        self.st(|s, m| {
            if !s.filter_on {
                return None;
            }
            let p = m.predict(x);
            if p < s.tau {
                Some(format!("Learning mode: the learned score {:.0}% is under the cut-off of {:.0}% (strictness {:.2}).", p * 100.0, s.tau * 100.0, s.strictness))
            } else {
                None
            }
        })
    }

    // ---------------------------------------------------------------- samples

    /// Store the compact feature vector of a new entry (one small row; the outcome is filled in when the trade closes).
    pub fn record_entry(&self, position_id: i64, lane: &str, ts: i64, mode: &str, x: &[f32; NF]) {
        if !self.active() || crate::learning::is_shadow(lane) {
            return;
        }
        self.db.with_conn(|c| {
            let _ = c.execute("INSERT OR REPLACE INTO lm_samples(position_id,ts,lane,mode,x) VALUES(?,?,?,?,?)", params![position_id, ts, lane, mode, x_to_blob(x)]);
        });
    }

    /// The standard outcome of a sample arrived: the online model learns from it in O(1), and a refit starts when one is due.
    /// Returns true when a background refit was started.
    pub fn on_label(self: &Arc<Self>, sample_id: i64, ret: f64, now: i64) -> bool {
        if !self.active() {
            return false;
        }
        let row = self.db.with_conn(|c| c.query_row("SELECT x FROM lm_samples WHERE position_id=? AND y IS NULL", params![sample_id], |r| r.get::<_, Vec<u8>>(0)).optional().ok().flatten());
        let Some(x) = row.as_deref().and_then(blob_to_x) else { return false };
        let win = ret > 0.0;
        self.db.with_conn(|c| {
            let _ = c.execute("UPDATE lm_samples SET y=?, ret=?, closed_ts=? WHERE position_id=?", params![win as i64, ret, now, sample_id]);
        });
        let due = {
            let lm = self.cfg();
            let mut due = false;
            self.st(|s, m| {
                m.update(&x, win, ret);
                s.since_refit += 1;
                if s.since_refit >= lm.refit_every && m.n >= lm.min_samples as u64 {
                    due = true;
                }
            });
            due
        };
        self.save_state();
        if due && !self.refitting.swap(true, Ordering::AcqRel) {
            let me = self.clone();
            std::thread::Builder::new()
                .name("lm-refit".into())
                .spawn(move || {
                    let _ = me.refit(now);
                    me.refitting.store(false, Ordering::Release);
                })
                .ok();
            return true;
        }
        false
    }

    /// A sample whose outcome could not be measured is dropped.
    pub fn drop_sample(&self, sample_id: i64) {
        self.db.with_conn(|c| {
            let _ = c.execute("DELETE FROM lm_samples WHERE position_id=? AND y IS NULL", params![sample_id]);
        });
    }

    /// Stream rows `skip..skip+take` of the closed samples in time order, a chunk at a time (the database lock is released between
    /// chunks, and no more than one chunk is ever in memory).
    fn stream_rows(&self, skip: i64, take: i64, mut f: impl FnMut(&[f32; NF], bool, f64, bool)) {
        const CHUNK: i64 = 1500;
        let mut done = 0i64;
        while done < take {
            let n = CHUNK.min(take - done);
            let got = self.db.with_conn(|c| {
                let Ok(mut st) = c.prepare_cached("SELECT x,y,ret,position_id FROM lm_samples WHERE y IS NOT NULL ORDER BY closed_ts, position_id LIMIT ? OFFSET ?") else { return 0 };
                let Ok(mut rows) = st.query(params![n, skip + done]) else { return 0 };
                let mut got = 0;
                while let Ok(Some(r)) = rows.next() {
                    got += 1;
                    let (Ok(b), Ok(y), Ok(ret), Ok(id)) = (r.get::<_, Vec<u8>>(0), r.get::<_, i64>(1), r.get::<_, f64>(2), r.get::<_, i64>(3)) else { continue };
                    if let Some(x) = blob_to_x(&b) {
                        f(&x, y != 0, ret, id > 0);
                    }
                }
                got
            });
            if got == 0 {
                break;
            }
            done += got;
        }
    }

    fn rows_total(&self) -> i64 {
        self.db.with_conn(|c| c.query_row("SELECT COUNT(*) FROM lm_samples WHERE y IS NOT NULL", [], |r| r.get::<_, i64>(0)).unwrap_or(0))
    }

    /// Refit and validate on a time-ordered holdout, streaming the stored rows. May change the dial (logged, undoable).
    pub fn refit(&self, now: i64) -> Option<RefitReport> {
        let lm = self.cfg();
        let total = self.rows_total();
        if total < lm.min_samples as i64 {
            return None;
        }
        let window = total.min(REFIT_WINDOW);
        let skip = total - window;
        let n_hold = ((window as f64 * lm.holdout_pct / 100.0).round() as i64).clamp(20, window / 2);
        let n_train = window - n_hold;
        // 1. a fresh model on the older part (two passes)
        let mut cand = OnlineModel::default();
        for _ in 0..2 {
            self.stream_rows(skip, n_train, |x, w, r, _| cand.update(x, w, r));
        }
        // 2. training score histogram (for the cut-off) and the holdout scores
        let mut hist = vec![0u32; HIST_BINS];
        // cut-offs and the dial's holdout gain are judged on entered coins only: rejected ones teach the model but were never trades
        self.stream_rows(skip, n_train, |x, _, _, entered| {
            if entered {
                let p = cand.predict(x);
                hist[((p * HIST_BINS as f64) as usize).min(HIST_BINS - 1)] += 1;
            }
        });
        let mut hs: Vec<(f64, bool, f64)> = Vec::with_capacity(n_hold as usize);
        self.stream_rows(skip + n_train, n_hold, |x, w, r, entered| {
            if entered {
                hs.push((cand.predict(x), w, r))
            }
        });
        let scores: Vec<f64> = hs.iter().map(|h| h.0).collect();
        let wins: Vec<bool> = hs.iter().map(|h| h.1).collect();
        let rets: Vec<f64> = hs.iter().map(|h| h.2).collect();
        let auc_v = auc(&scores, &wins);
        let mean_all = crate::stats::mean(&rets);
        let (s_now, frozen, started) = self.st(|s, _| (s.strictness, s.freeze_refits, s.refits));
        let _ = started;
        let s_next = (s_now + lm.step).min(1.0);
        let gain = |s: f64| -> Option<(f64, f64, f64)> {
            let tau = tau_from_hist(&hist, filter_drop(s));
            gain_ci(&hs, tau, lm.bootstrap_resamples, 0xC0FFEE ^ (s * 1000.0) as u64)
        };
        let g_now = gain(s_now);
        let g_next = gain(s_next);
        let cold = self.market_cold.load(Ordering::Relaxed);
        let informative = auc_v.map(|a| a >= 0.55).unwrap_or(false) && hs.len() >= 60;
        let mut rep = RefitReport {
            ts: now,
            rows: window as u32,
            train: n_train as u32,
            holdout: hs.len() as u32,
            auc: auc_v,
            base_win_pct: if wins.is_empty() { 0.0 } else { wins.iter().filter(|w| **w).count() as f64 / wins.len() as f64 * 100.0 },
            holdout_mean_pct: mean_all * 100.0,
            gain_now_pct: g_now.map(|g| g.0 * 100.0),
            gain_now_low_pct: g_now.map(|g| g.1 * 100.0),
            gain_next_pct: g_next.map(|g| g.0 * 100.0),
            gain_next_low_pct: g_next.map(|g| g.1 * 100.0),
            ..Default::default()
        };
        // 3. the decision
        let mut new_s = s_now;
        let why: String;
        let filter_ok = informative && g_now.map(|g| g.1 > 0.0).unwrap_or(false);
        if frozen > 0 {
            rep.decision = "hold".into();
            why = format!("The dial is held for {frozen} more refit(s) after your undo.");
        } else if cold && s_now > lm.min_strictness {
            new_s = (s_now - lm.step).max(lm.min_strictness);
            rep.decision = "loosen".into();
            why = "The market mode is Cold, so the dial loosens one step.".into();
        } else if informative && g_now.map(|g| g.2 < 0.0).unwrap_or(false) && s_now > lm.min_strictness {
            new_s = (s_now - lm.step).max(lm.min_strictness);
            rep.decision = "loosen".into();
            why = "On coins the model never saw, filtering by its score made results worse, so the dial loosens one step.".into();
        } else if informative && s_next > s_now + 1e-9 && g_next.map(|g| g.1 > 0.0).unwrap_or(false) {
            new_s = s_next;
            rep.decision = "tighten".into();
            why = format!("On {} newer coins the model never saw, filtering at strictness {:.2} improved the average return by {:+.2} points (95% range starts at {:+.2}), so the dial tightens one step.", hs.len(), s_next, rep.gain_next_pct.unwrap_or(0.0), rep.gain_next_low_pct.unwrap_or(0.0));
        } else {
            rep.decision = "hold".into();
            why = if !informative { format!("The model is not informative yet (holdout AUC {}), so the dial stays.", auc_v.map(|a| format!("{a:.2}")).unwrap_or("n/a".into())) } else { "The holdout does not show that a stricter filter is better yet, so the dial stays.".into() };
        }
        // 4. deploy: the model is refit on every stored row (the holdout included) and the filter state is updated
        let mut full = OnlineModel::default();
        for _ in 0..2 {
            self.stream_rows(skip, window, |x, w, r, _| full.update(x, w, r));
        }
        let mut hist_full = vec![0u32; HIST_BINS];
        self.stream_rows(skip, window, |x, _, _, entered| {
            if entered {
                hist_full[((full.predict(x) * HIST_BINS as f64) as usize).min(HIST_BINS - 1)] += 1
            }
        });
        let filter_on = informative && if new_s == s_now { filter_ok } else if rep.decision == "tighten" { true } else { false };
        let tau = tau_from_hist(&hist_full, filter_drop(new_s));
        rep.text = format!("Refit on {} stored trades ({} to train, {} newest held out). Holdout AUC {}. Win rate {:.0}%. {}", window, n_train, hs.len(), auc_v.map(|a| format!("{a:.2}")).unwrap_or("n/a".into()), rep.base_win_pct, why);
        let changed = (new_s - s_now).abs() > 1e-9;
        self.st(|s, m| {
            *m = full;
            s.hist = hist_full;
            s.tau = tau;
            s.filter_on = filter_on;
            s.since_refit = 0;
            s.refits += 1;
            s.freeze_refits = s.freeze_refits.saturating_sub(1);
            s.strictness = new_s;
        });
        self.save_state();
        self.db.kv_set("lm.refit", &serde_json::to_string(&rep).unwrap_or_default());
        if changed {
            let ev = format!("holdout AUC {}; {}", auc_v.map(|a| format!("{a:.2}")).unwrap_or("n/a".into()), rep.text);
            self.log_change(now, "strictness", s_now, new_s, &why, &ev);
            self.note(now, "learning-mode", &format!("Learning mode moved the strictness dial from {s_now:.2} to {new_s:.2}. {why}"));
            self.dirty.store(true, Ordering::Release);
        } else {
            self.note(now, "learning-mode-refit", &rep.text);
        }
        Some(rep)
    }

    // ---------------------------------------------------------------- commands (Settings, Learning)

    pub fn set_enabled(&self, on: bool, now: i64) -> String {
        let before = self.enabled();
        self.st(|s, _| s.on = on);
        self.save_state();
        if before != on {
            self.log_change(now, "switch", before as i32 as f64, on as i32 as f64, if on { "You switched learning mode on." } else { "You switched learning mode off." }, "");
            self.dirty.store(true, Ordering::Release);
        }
        if on { "Learning mode is on.".into() } else { "Learning mode is off. The lanes use their shipped settings.".into() }
    }

    /// Set the dial by hand (0 to 1). Logged with an undo.
    pub fn set_strictness(&self, v: f64, now: i64) -> String {
        let lm = self.cfg();
        let v = v.clamp(lm.min_strictness, 1.0);
        let before = self.st(|s, _| s.strictness);
        if (before - v).abs() < 1e-9 {
            return "The dial is already there.".into();
        }
        let tau = self.st(|s, _| tau_from_hist(&s.hist, filter_drop(v)));
        self.st(|s, _| {
            s.strictness = v;
            s.tau = tau;
            s.filter_on = false; // a hand-set dial waits for the next refit to confirm the filter
            s.freeze_refits = 2;
        });
        self.save_state();
        self.log_change(now, "strictness", before, v, "You set the strictness by hand.", "");
        self.dirty.store(true, Ordering::Release);
        format!("Strictness is now {v:.2}. The next two refits will not move it.")
    }

    pub fn undo(&self, id: i64, now: i64) -> String {
        let row: Option<(String, f64, f64, String)> = self.db.with_conn(|c| c.query_row("SELECT kind,before,after,status FROM lm_changes WHERE id=?", params![id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).optional().ok().flatten());
        let Some((kind, before, _after, status)) = row else { return "No such change.".into() };
        if status != "applied" {
            return format!("That change is already {status}.");
        }
        match kind.as_str() {
            "strictness" => {
                let tau = self.st(|s, _| tau_from_hist(&s.hist, filter_drop(before)));
                self.st(|s, _| {
                    s.strictness = before;
                    s.tau = tau;
                    s.filter_on = false;
                    s.freeze_refits = 2;
                });
            }
            "switch" => self.st(|s, _| s.on = before > 0.5),
            _ => return "That change cannot be undone.".into(),
        }
        self.db.with_conn(|c| {
            let _ = c.execute("UPDATE lm_changes SET status='undone' WHERE id=?", params![id]);
        });
        self.save_state();
        self.note(now, "learning-mode-undo", &format!("You undid a learning mode change. The {kind} is back to {before:.2}."));
        self.dirty.store(true, Ordering::Release);
        format!("Undone. The {kind} is back to {before:.2}.")
    }

    /// Save new learning mode settings (Settings > Advanced). The cap, refit interval and loose bounds apply at once.
    pub fn save_settings(&self, json: &str) -> Result<String, String> {
        let v: serde_json::Value = serde_json::from_str(json).map_err(|_| "Could not read those values.".to_string())?;
        let mut lm = self.cfg();
        let num = |k: &str| v.get(k).and_then(|x| x.as_f64());
        if let Some(x) = num("startStrictness") {
            lm.start_strictness = x;
        }
        if let Some(x) = num("refitEvery") {
            lm.refit_every = x as u32;
        }
        if let Some(x) = num("looseFactor") {
            lm.loose_factor = x;
        }
        if let Some(x) = num("capPerHour") {
            lm.explorer.cap_per_hour = x as u32;
        }
        if let Some(t) = v.get("looseBounds").and_then(|x| x.as_str()) {
            let mut m = std::collections::BTreeMap::new();
            for line in t.lines().map(|l| l.trim()).filter(|l| !l.is_empty()) {
                let (k, val) = line.split_once('=').ok_or_else(|| format!("\"{line}\" needs the form key=value."))?;
                let n: f64 = val.trim().parse().map_err(|_| format!("\"{}\" is not a number.", val.trim()))?;
                if crate::learning::PARAMS.iter().all(|p| p.key != k.trim()) && !k.trim().contains('.') {
                    return Err(format!("\"{}\" is not an entry gate name.", k.trim()));
                }
                m.insert(k.trim().to_string(), n);
            }
            lm.loose_bounds = m;
        }
        lm.check()?;
        self.db.kv_set("lm.settings", &serde_json::to_string(&lm).unwrap_or_default());
        let start_changed = {
            let mut old = self.cfg.lock().unwrap();
            let c = (old.start_strictness - lm.start_strictness).abs() > 1e-9;
            *old = lm.clone();
            c
        };
        // the starting value moves the dial only while no refit has ever changed it
        if start_changed && self.st(|s, _| s.refits == 0) {
            self.st(|s, _| s.strictness = lm.start_strictness);
            self.save_state();
        }
        self.dirty.store(true, Ordering::Release);
        Ok("Saved. The new numbers are in use now.".into())
    }

    // ---------------------------------------------------------------- views

    pub fn changes(&self, limit: u32) -> Vec<ChangeView> {
        self.db.with_conn(|c| {
            let Ok(mut st) = c.prepare("SELECT id,ts,kind,COALESCE(before,0),COALESCE(after,0),COALESCE(why,''),status FROM lm_changes ORDER BY id DESC LIMIT ?") else { return vec![] };
            st.query_map(params![limit], |r| Ok(ChangeView { id: r.get(0)?, ts: r.get(1)?, kind: r.get(2)?, before: r.get(3)?, after: r.get(4)?, why: r.get(5)?, status: r.get(6)? })).map(|it| it.flatten().collect()).unwrap_or_default()
        })
    }

    /// The features the model leans on most, in plain words.
    pub fn top_features(&self, k: usize) -> Vec<FeatureView> {
        let g = self.inner.lock().unwrap();
        top_features(&g.model, k)
    }

    pub fn last_refit(&self) -> Option<RefitReport> {
        self.db.kv_get("lm.refit").and_then(|j| serde_json::from_str(&j).ok())
    }

    pub fn view(&self, now: i64) -> CurriculumView {
        let lm = self.cfg();
        let style = lm.explorer.style.clone();
        let (s, n, filter_on, refits, since, wins_model) = self.st(|s, m| (s.strictness, m.n, s.filter_on, s.refits, s.since_refit, m.wins));
        let _ = wins_model;
        let (collected, pnl, wins): (i64, f64, i64) = self.db.with_conn(|c| c.query_row("SELECT COUNT(*), COALESCE(SUM(pnl_sol),0), COALESCE(SUM(pnl_sol>0),0) FROM positions WHERE lane=? AND state='CLOSED' AND kind='trade'", params![style], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap_or((0, 0.0, 0)));
        let today0 = crate::timefmt::local_day_start(now);
        let per_day = self.per_day(&style, now, 14);
        let trades_today = per_day.last().map(|d| d.learning).unwrap_or(0);
        let _ = today0;
        let last = self.last_refit();
        let auc_v = last.as_ref().and_then(|r| r.auc);
        let active = self.active();
        let next_step = if !active {
            if self.live { "Learning mode is off in live mode.".into() } else { "Learning mode is switched off.".into() }
        } else if (n as u32) < lm.min_samples {
            format!("Collect {} more closed trades before the first check of what works.", lm.min_samples as u64 - n.min(lm.min_samples as u64))
        } else {
            format!("The next check of the model comes after {} more closed trades.", lm.refit_every.saturating_sub(since))
        };
        CurriculumView {
            ts: now,
            enabled: self.enabled(),
            active,
            strictness: if active { s } else { 1.0 },
            start_strictness: lm.start_strictness,
            trades_collected: collected.max(0) as u32,
            trades_today,
            cap_per_hour: lm.explorer.cap_per_hour,
            last_hour: self.explorer_last_hour(now),
            explorer_pnl_sol: pnl,
            explorer_win_pct: if collected > 0 { wins as f64 / collected as f64 * 100.0 } else { 0.0 },
            model_n: n as u32,
            auc: auc_v,
            filter_on,
            refits,
            next_refit_in: lm.refit_every.saturating_sub(since),
            top: self.top_features(4),
            next_step,
            last_refit: last,
            per_day,
            changes: self.changes(8),
            settings: SettingsView { start_strictness: lm.start_strictness, refit_every: lm.refit_every, loose_factor: lm.loose_factor, cap_per_hour: lm.explorer.cap_per_hour, loose_bounds: lm.loose_bounds.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("\n"), explorer_size_sol: lm.explorer.size_sol },
            demo: false,
        }
    }

    /// Trades started per day for the last `days` days: the explorer ("learning") and every other lane ("main").
    pub fn per_day(&self, style: &str, now: i64, days: i64) -> Vec<DayView> {
        let day_ms = 86_400_000i64;
        // local days: the buckets roll over at the user's midnight, like the top bar and the daily loss limit
        let off = crate::timefmt::offset_ms_at(now);
        let start = crate::timefmt::local_day_start(now) - (days - 1) * day_ms;
        let rows: Vec<(i64, i64, i64)> = self.db.with_conn(|c| {
            let Ok(mut st) = c.prepare("SELECT (entry_ms+?3)/86400000, lane=?1, COUNT(*) FROM positions WHERE entry_ms>=?2 AND kind='trade' GROUP BY 1,2") else { return vec![] };
            st.query_map(params![style, start, off], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).map(|it| it.flatten().collect()).unwrap_or_default()
        });
        (0..days)
            .map(|i| {
                let d = (start + off).div_euclid(day_ms) + i;
                let learning = rows.iter().filter(|r| r.0 == d && r.1 == 1).map(|r| r.2).sum::<i64>() as u32;
                let main = rows.iter().filter(|r| r.0 == d && r.1 == 0).map(|r| r.2).sum::<i64>() as u32;
                DayView { day: crate::timefmt::date_local(d * day_ms - off + day_ms / 2), learning, main }
            })
            .collect()
    }

    /// Lines for the Obsidian Memory.md and Lessons notes.
    pub fn memory_lines(&self, now: i64) -> Vec<String> {
        let v = self.view(now);
        let mut out = vec![];
        if !v.enabled {
            return out;
        }
        out.push(format!("Strictness dial: {:.2} (started at {:.2}). {} learning trades collected, {} of them today.", v.strictness, v.start_strictness, v.trades_collected, v.trades_today));
        if let Some(r) = &v.last_refit {
            out.push(r.text.clone());
        } else {
            out.push(v.next_step.clone());
        }
        for f in &v.top {
            out.push(f.text.clone());
        }
        for c in v.changes.iter().take(5) {
            out.push(format!("{}: {} {:.2} to {:.2} ({}). {}", crate::timefmt::date_local(c.ts), c.kind, c.before, c.after, c.status, c.why));
        }
        out
    }

    // ---------------------------------------------------------------- housekeeping

    /// Drop stored rows past the retention and over the cap (oldest first). Returns rows removed.
    pub fn prune(&self, now: i64) -> usize {
        let lm = self.cfg();
        let cutoff = now - lm.retention_days as i64 * 86_400_000;
        self.db.with_conn(|c| {
            let a = c.execute("DELETE FROM lm_samples WHERE ts < ?", params![cutoff]).unwrap_or(0);
            let b = c.execute("DELETE FROM lm_samples WHERE position_id IN (SELECT position_id FROM lm_samples ORDER BY ts DESC LIMIT -1 OFFSET ?)", params![lm.max_sample_rows as i64]).unwrap_or(0);
            let _ = c.execute("DELETE FROM labels WHERE ts < ?", params![cutoff]);
            let d = c.execute("DELETE FROM lm_changes WHERE ts < ?", params![now - 365 * 86_400_000]).unwrap_or(0);
            a + b + d
        })
    }
}

/// Share of the lowest-scored entries the learned filter drops at strictness `s`: nothing at 0, 70% at 1.
pub fn filter_drop(s: f64) -> f64 {
    (0.7 * s.clamp(0.0, 1.0)).clamp(0.0, 0.7)
}

/// The score under which `drop` of the training scores lie.
pub fn tau_from_hist(hist: &[u32], drop: f64) -> f64 {
    let total: u64 = hist.iter().map(|h| *h as u64).sum();
    if total == 0 || drop <= 0.0 {
        return 0.0;
    }
    let want = (total as f64 * drop) as u64;
    let mut acc = 0u64;
    for (i, h) in hist.iter().enumerate() {
        acc += *h as u64;
        if acc >= want {
            return (i + 1) as f64 / hist.len() as f64;
        }
    }
    1.0
}

/// Expectancy gain (return of the kept entries minus the return of all of them) of keeping only scores at or above `tau`, with a
/// paired bootstrap 95% range: (gain, low, high). None when fewer than 30 entries are kept.
pub fn gain_ci(hs: &[(f64, bool, f64)], tau: f64, resamples: u32, seed: u64) -> Option<(f64, f64, f64)> {
    let n = hs.len();
    let kept: usize = hs.iter().filter(|h| h.0 >= tau).count();
    if n < 30 || kept < 30 {
        return None;
    }
    let stat = |idx: &mut dyn Iterator<Item = usize>| -> f64 {
        let (mut sk, mut nk, mut sa, mut na) = (0.0, 0.0, 0.0, 0.0);
        for i in idx {
            sa += hs[i].2;
            na += 1.0;
            if hs[i].0 >= tau {
                sk += hs[i].2;
                nk += 1.0;
            }
        }
        if nk == 0.0 { 0.0 } else { sk / nk - sa / na }
    };
    let g = stat(&mut (0..n));
    let mut rng = Rng::new(seed | 1);
    let mut gs: Vec<f64> = (0..resamples.max(200))
        .map(|_| {
            let picks: Vec<usize> = (0..n).map(|_| (rng.f64() * n as f64) as usize % n).collect();
            stat(&mut picks.into_iter())
        })
        .collect();
    gs.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let at = |q: f64| gs[(((gs.len() - 1) as f64) * q).round() as usize];
    Some((g, at(0.025), at(0.975)))
}

pub fn top_features(m: &OnlineModel, k: usize) -> Vec<FeatureView> {
    if m.n < 50 {
        return vec![];
    }
    let mut idx: Vec<usize> = (0..NF).filter(|i| !NAMES[*i].starts_with("holder_") && NAMES[*i] != "x_known" && NAMES[*i] != "sig_blocks").collect();
    idx.sort_by(|a, b| m.w[*b].abs().partial_cmp(&m.w[*a].abs()).unwrap_or(std::cmp::Ordering::Equal));
    let mut out = vec![];
    for i in idx {
        if out.len() >= k {
            break;
        }
        // the split at the cut that separates the winners best, with at least 30 trades on each side
        let mut best: Option<(usize, f64, f64, f64, f64)> = None;
        for cut in 1..NB {
            let (nh, wh, nl, wl) = m.split(i, cut);
            if nh >= 30.0 && nl >= 30.0 {
                let gap = (wh - wl).abs();
                if best.map(|b| gap > (b.2 - b.4).abs()).unwrap_or(true) {
                    best = Some((cut, nh, wh, nl, wl));
                }
            }
        }
        let Some((cut, _nh, wh, _nl, wl)) = best else { continue };
        if (wh - wl).abs() < 0.03 {
            continue;
        }
        let up = wh > wl;
        let thr = m.mean[i] + edge_z(cut) * m.std(i);
        let label = LABELS[i];
        let is_flag = matches!(NAMES[i], "telegram" | "mode_hot" | "mode_cold" | "holder_sampled" | "x_known");
        let text = if is_flag {
            format!("Trades with {label} win {:.0}% of the time, against {:.0}% without.", if up { wh } else { wl } * 100.0, if up { wl } else { wh } * 100.0)
        } else {
            format!("Trades with higher {label} win {} often: about {:.0}% above {}, {:.0}% below.", if up { "more" } else { "less" }, wh * 100.0, readable(NAMES[i], thr), wl * 100.0)
        };
        out.push(FeatureView { label: label.to_string(), up, text, strength: m.w[i].abs() });
    }
    out
}

/// A threshold in the feature's own units (the stored vector uses ln(1+x) for counts).
fn readable(name: &str, v: f64) -> String {
    match name {
        "buyers" | "buys" | "sells" | "trades_per_min" | "creator_launches_1h" | "buyers_life" => format!("{:.0}", v.exp_m1().max(0.0)),
        "age_secs" => format!("{:.0} s", v.exp_m1().max(0.0)),
        "mcap_sol" | "init_mcap" => format!("{:.0} SOL", v.exp_m1().max(0.0)),
        "price_over_launch" => format!("{:.1}x", v.exp_m1().max(0.0)),
        "curve_sol" => format!("{v:.1} SOL"),
        "progress_pct" | "drop_from_peak" | "top_holder_pct" | "insiders_pct" => format!("{v:.0}%"),
        "launch_group_pct" => format!("{v:.0}%"),
        "flow_60" | "flow_300" => format!("{:+.1} SOL", v.signum() * v.abs().exp_m1()),
        _ => format!("{v:.1}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lcg(seed: &mut u64) -> f64 {
        *seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((*seed >> 33) as f64) / (1u64 << 31) as f64
    }

    fn gauss(seed: &mut u64) -> f64 {
        let (a, b) = (lcg(seed).max(1e-12), lcg(seed));
        (-2.0 * a.ln()).sqrt() * (2.0 * std::f64::consts::PI * b).cos()
    }

    /// Synthetic trades where feature 1 (buyers) helps and feature 3 (sells) hurts; the rest is noise.
    fn synth(n: usize, seed: &mut u64) -> Vec<([f32; NF], bool, f64)> {
        (0..n)
            .map(|_| {
                let mut x = [0f32; NF];
                for v in x.iter_mut() {
                    *v = (gauss(seed) * 2.0 + 5.0) as f32;
                }
                let z = 1.6 * (x[1] as f64 - 5.0) / 2.0 - 1.2 * (x[3] as f64 - 5.0) / 2.0;
                let p = sigmoid(z - 0.2);
                let win = lcg(seed) < p;
                (x, win, if win { 0.3 } else { -0.25 })
            })
            .collect()
    }

    #[test]
    fn interpolation_runs_from_the_loose_bound_at_0_to_the_shipped_value_at_1() {
        assert_eq!(interp(2.0, 10.0, 0.0), 2.0);
        assert_eq!(interp(2.0, 10.0, 1.0), 10.0);
        assert!((interp(2.0, 10.0, 0.3) - 4.4).abs() < 1e-9);
        // a maximum gate: loose is HIGHER
        assert!((interp(20.0, 10.0, 0.5) - 15.0).abs() < 1e-9);
        // out of range dials are clamped
        assert_eq!(interp(2.0, 10.0, 5.0), 10.0);
        assert_eq!(interp(2.0, 10.0, -1.0), 2.0);
    }

    #[test]
    fn the_loose_bound_is_only_ever_looser_never_tighter_than_shipped() {
        let mut lm = LearningModeCfg::default();
        assert!((loose_bound(&lm, "k", 10.0, true, false) - 4.0).abs() < 1e-9);
        assert!((loose_bound(&lm, "k", 10.0, false, false) - 16.0).abs() < 1e-9);
        // a configured value on the tight side is ignored
        lm.loose_bounds.insert("k".into(), 50.0);
        assert_eq!(loose_bound(&lm, "k", 10.0, true, false), 10.0);
        lm.loose_bounds.insert("k".into(), 2.0);
        assert_eq!(loose_bound(&lm, "k", 10.0, true, false), 2.0);
        // whole-number gates keep at least 1 when shipped at 1 or more
        assert_eq!(loose_bound(&lm, "other", 2.0, true, true), 1.0);
    }

    fn cfg() -> Config {
        Config::load(std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../config.json"))).unwrap()
    }

    #[test]
    fn the_dial_moves_only_soft_entry_gates_and_never_the_hard_checks_size_fees_or_loss_limits() {
        let c = cfg();
        let lm = c.learning_mode.clone();
        for lane in crate::learning::real_lanes(&c) {
            let base = crate::learning::lane_baseline(&c, &lane);
            let mut t = base.clone();
            let moved = apply_dial(&lm, 0.0, &c, &lane, &mut t);
            // every Scam Shield filter is fixed; the one exception is the wash-volume buyer minimum, a whitelisted entry gate (paper only)
            let mut f = t.cfg.filters.clone();
            f.wash_min_buyers_60s = base.cfg.filters.wash_min_buyers_60s;
            assert_eq!(f, base.cfg.filters, "{lane}: Scam Shield filters must not move");
            assert!(t.cfg.filters.wash_min_buyers_60s <= base.cfg.filters.wash_min_buyers_60s, "{lane}: wash volume may only loosen");
            assert_eq!(t.cfg.risk, base.cfg.risk, "{lane}: size and loss limits must not move");
            assert_eq!(t.cfg.fees, base.cfg.fees, "{lane}: fees must not move");
            assert_eq!(t.cfg.paper, base.cfg.paper);
            assert_eq!(t.cfg.exits, base.cfg.exits, "{lane}: exits are not gates");
            assert_eq!(t.weights, base.weights);
            // every gate that moved is an entry gate of the lane's own whitelist and is looser than shipped
            for p in lane_params(&c, &lane) {
                let (a, b) = ((p.get)(&base), (p.get)(&t));
                match p.kind {
                    Kind::Entry(true) => assert!(b <= a + 1e-9, "{lane} {} {a} -> {b}", p.key),
                    Kind::Entry(false) => assert!(b >= a - 1e-9, "{lane} {} {a} -> {b}", p.key),
                    _ => assert_eq!(a, b, "{lane} {}: only entry gates move", p.key),
                }
            }
            let _ = moved;
            assert!(crate::learning::valid_for(crate::learning::family(&c, &lane), &t).is_ok(), "{lane}: still a valid config");
            // at 1.0 nothing moves
            let mut t1 = base.clone();
            assert_eq!(apply_dial(&lm, 1.0, &c, &lane, &mut t1), 0);
        }
        // the momentum lane really does loosen
        let mut t = crate::learning::lane_baseline(&c, "momentum");
        let before = t.cfg.observation.min_score;
        assert!(apply_dial(&lm, 0.3, &c, "momentum", &mut t) > 0);
        assert!(t.cfg.observation.min_score < before);
    }

    #[test]
    fn online_sgd_recovers_a_known_signal_from_synthetic_data() {
        let mut seed = 7u64;
        let rows = synth(6000, &mut seed);
        let mut m = OnlineModel::default();
        for (x, w, r) in rows.iter().take(5000) {
            m.update(x, *w, *r);
        }
        let w = m.weights();
        assert!(w[1] > 0.5, "buyers should be a positive signal: {}", w[1]);
        assert!(w[3] < -0.4, "sells should be a negative signal: {}", w[3]);
        let noise = (0..NF).filter(|i| *i != 1 && *i != 3).map(|i| w[i].abs()).fold(0.0, f64::max);
        assert!(noise < w[1].abs().min(w[3].abs()), "noise weights stay smaller than the signal: {noise}");
        // out of sample AUC well above chance
        let held = &rows[5000..];
        let a = auc(&held.iter().map(|h| m.predict(&h.0)).collect::<Vec<_>>(), &held.iter().map(|h| h.1).collect::<Vec<_>>()).unwrap();
        assert!(a > 0.72, "auc {a}");
        // the model state is a few kilobytes, whatever the number of trades
        assert!(serde_json::to_string(&m).unwrap().len() < 40_000);
    }

    #[test]
    fn auc_is_0_5_for_ties_and_1_for_a_perfect_ranking() {
        assert_eq!(auc(&[0.5, 0.5, 0.5, 0.5], &[true, false, true, false]), Some(0.5));
        assert_eq!(auc(&[0.1, 0.2, 0.8, 0.9], &[false, false, true, true]), Some(1.0));
        assert_eq!(auc(&[0.1, 0.2], &[true, true]), None);
    }

    fn db_with(rows: &[([f32; NF], bool, f64)], lane: &str) -> (Arc<Db>, Arc<Curriculum>, Config) {
        let db = Arc::new(Db::open(":memory:").unwrap());
        crate::learning::init(&db);
        let mut c = cfg();
        c.learning_mode.min_samples = 100;
        c.learning_mode.refit_every = 100;
        let cur = Arc::new(Curriculum::new(db.clone(), &c));
        for (i, (x, w, r)) in rows.iter().enumerate() {
            let id = i as i64 + 1;
            db.with_conn(|cn| {
                let _ = cn.execute("INSERT INTO lm_samples(position_id,ts,lane,mode,x,y,ret,closed_ts) VALUES(?,?,?,?,?,?,?,?)", params![id, id * 1000, lane, "normal", x_to_blob(x), *w as i64, r, id * 1000 + 500]);
            });
        }
        (db, cur, c)
    }

    #[test]
    fn the_holdout_tightens_the_dial_only_when_the_filter_beats_no_filter_and_not_on_noise() {
        // a real signal: the learned filter helps on the held-out newest rows, so the dial goes up one step
        let mut seed = 11u64;
        let rows = synth(1500, &mut seed);
        let (_db, cur, c) = db_with(&rows, "explorer");
        let rep = cur.refit(10_000).unwrap();
        assert!(rep.auc.unwrap() > 0.7, "auc {:?}", rep.auc);
        assert_eq!(rep.decision, "tighten", "{rep:?}");
        assert!((cur.strictness() - (c.learning_mode.start_strictness + c.learning_mode.step)).abs() < 1e-9);
        assert_eq!(cur.changes(5).len(), 1);
        assert!(cur.take_dirty());

        // pure noise: the labels do not depend on the features, so the dial must not move
        let mut seed = 99u64;
        let noise: Vec<_> = synth(1500, &mut seed).into_iter().map(|(x, _, _)| { let w = lcg(&mut seed) < 0.45; (x, w, if w { 0.3 } else { -0.25 }) }).collect();
        let (_db2, cur2, c2) = db_with(&noise, "explorer");
        let rep2 = cur2.refit(10_000).unwrap();
        assert_ne!(rep2.decision, "tighten", "noise must not tighten: {rep2:?}");
        assert!((cur2.strictness() - c2.learning_mode.start_strictness).abs() < 1e-9);
        assert!(!cur2.take_dirty());
    }

    #[test]
    fn a_cold_market_loosens_the_dial_and_the_dial_stays_inside_its_bounds() {
        let mut seed = 5u64;
        let rows = synth(1200, &mut seed);
        let (_db, cur, c) = db_with(&rows, "explorer");
        cur.set_market_cold(true);
        for i in 0..40 {
            cur.refit(10_000 + i);
            let s = cur.strictness();
            assert!(s >= c.learning_mode.min_strictness - 1e-9 && s <= 1.0 + 1e-9);
        }
        assert!(cur.strictness() <= c.learning_mode.start_strictness + 1e-9);
        // and a tightening run can never pass 1.0
        let (_db2, cur2, _) = db_with(&rows, "explorer");
        for i in 0..60 {
            cur2.refit(20_000 + i);
            cur2.st(|s, _| s.freeze_refits = 0);
        }
        assert!(cur2.strictness() <= 1.0 + 1e-9);
    }

    #[test]
    fn a_hand_change_can_be_undone_and_the_dial_is_held_for_two_refits() {
        let mut seed = 3u64;
        let rows = synth(1200, &mut seed);
        let (_db, cur, c) = db_with(&rows, "explorer");
        let before = cur.strictness();
        cur.set_strictness(0.8, 1);
        assert!((cur.strictness() - 0.8).abs() < 1e-9);
        let id = cur.changes(1)[0].id;
        assert!(cur.undo(id, 2).starts_with("Undone"));
        assert!((cur.strictness() - before).abs() < 1e-9);
        assert_eq!(cur.changes(1)[0].status, "undone");
        // held: the next refit leaves the dial where the user put it
        let rep = cur.refit(3).unwrap();
        assert_eq!(rep.decision, "hold");
        assert!((cur.strictness() - before).abs() < 1e-9);
        let _ = c;
    }

    #[test]
    fn the_state_survives_a_restart_and_loading_reads_only_the_small_model_not_the_trades() {
        let mut seed = 21u64;
        let rows = synth(1300, &mut seed);
        let (db, cur, c) = db_with(&rows, "explorer");
        cur.refit(10_000).unwrap();
        cur.set_strictness(0.55, 11_000);
        let w1 = cur.inner.lock().unwrap().model.weights().to_vec();
        let n1 = cur.inner.lock().unwrap().model.n;
        let blob = db.kv_get("lm.model").unwrap();
        assert!(blob.len() < 40_000, "the stored model is kilobytes: {}", blob.len());
        // a new process: only kv is read (the sample rows can be gone)
        db.with_conn(|cn| {
            let _ = cn.execute("DELETE FROM lm_samples", []);
        });
        let again = Curriculum::new(db.clone(), &c);
        assert!((again.strictness() - 0.55).abs() < 1e-9);
        assert_eq!(again.inner.lock().unwrap().model.n, n1);
        let w2 = again.inner.lock().unwrap().model.weights().to_vec();
        assert!(w1.iter().zip(w2.iter()).all(|(a, b)| (a - b).abs() < 1e-9));
        assert!(again.last_refit().is_some());
        assert_eq!(again.changes(10).len(), 2);
    }

    #[test]
    fn the_learned_filter_blocks_low_scores_only_after_validation_and_never_for_the_explorer() {
        let mut seed = 31u64;
        let rows = synth(1500, &mut seed);
        let (_db, cur, _c) = db_with(&rows, "explorer");
        let mut bad = [5f32; NF];
        bad[1] = -5.0;
        bad[3] = 15.0;
        let mut good = [5f32; NF];
        good[1] = 15.0;
        good[3] = -5.0;
        assert!(cur.gate("momentum", &bad).is_none(), "off before any validation");
        cur.refit(10_000).unwrap();
        assert!(cur.gate("momentum", &bad).is_some());
        assert!(cur.gate("momentum", &good).is_none());
        assert!(cur.gate("explorer", &bad).is_none(), "the explorer is never filtered");
        cur.set_enabled(false, 5);
        assert!(cur.gate("momentum", &bad).is_none());
    }

    #[test]
    fn the_new_features_see_buying_pick_up_and_the_launch_group_only_from_the_start() {
        let t = |ms: i64, slot: u64, user: &str, sol: f64, real: f64| crate::pump::Trade { user: user.into(), is_buy: true, sol, tokens: 3.0e7, slot, signature: format!("{user}{slot}"), recv_ms: ms, v_sol: 30.0 + real, v_tokens: 1.0e9, real_sol: real, ..Default::default() };
        let trades = [t(1_000, 5, "a", 1.0, 1.0), t(2_000, 6, "b", 1.0, 2.0), t(90_000, 90, "c", 4.0, 6.0)];
        let mut e = ExtraFeatures::default();
        trade_features(&mut e, &trades, "dev", 100_000);
        assert!((e.volume_growth - (4.5f64 / 2.5).ln()).abs() < 1e-9, "{}", e.volume_growth);
        assert!((e.launch_group_pct.unwrap() - 6.0).abs() < 1e-9, "{:?}", e.launch_group_pct);
        trade_features(&mut e, &[t(90_000, 90, "c", 1.0, 20.0)], "dev", 100_000);
        assert_eq!(e.launch_group_pct, None, "not seen from the start");
    }

    #[test]
    fn rows_with_the_older_feature_list_are_not_trained_on_again() {
        let db = Arc::new(Db::open(":memory:").unwrap());
        init(&db);
        db.with_conn(|cn| {
            let _ = cn.execute("INSERT INTO lm_samples(position_id,ts,lane,x,y,ret,closed_ts) VALUES(1,1,'momentum',?,1,0.5,2)", params![vec![0u8; 32 * 4]]);
        });
        init(&db);
        let left: i64 = db.with_conn(|cn| cn.query_row("SELECT COUNT(*) FROM lm_samples", [], |r| r.get(0)).unwrap());
        assert_eq!(left, 0);
    }

    #[test]
    fn a_refit_with_only_rejected_coins_holds_the_dial_and_the_filter_off() {
        let mut seed = 5u64;
        let rows = synth(400, &mut seed);
        let (db, cur, _c) = db_with(&rows, "rejected");
        db.with_conn(|cn| {
            let _ = cn.execute("UPDATE lm_samples SET position_id = -position_id", []);
        });
        let rep = cur.refit(10_000).unwrap();
        assert_eq!((rep.holdout, rep.auc, rep.decision.as_str()), (0, None, "hold"));
        assert!(cur.gate("momentum", &rows[0].0).is_none());
    }

    #[test]
    fn stored_rows_are_pruned_by_age_and_by_count() {
        let mut seed = 2u64;
        let rows = synth(300, &mut seed);
        let (db, cur, c) = db_with(&rows, "explorer");
        let now = 300 * 1000 + c.learning_mode.retention_days as i64 * 86_400_000 + 1;
        assert!(cur.prune(now) > 0, "rows older than the retention go");
        let left: i64 = db.with_conn(|cn| cn.query_row("SELECT COUNT(*) FROM lm_samples", [], |r| r.get(0)).unwrap());
        assert!(left < 300);
        cur.cfg.lock().unwrap().max_sample_rows = 1000;
    }
}
