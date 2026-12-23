//! Strategy allocator (paper only). About 25 paper lanes run at once; this steers paper attention toward the lanes that work while
//! every lane keeps being tried.
//!
//! - Each lane gets a weight between the exploration floor and 1 for every market mode (hot, normal, cold) and overall. The weight
//!   comes from a Bayesian bandit (Thompson sampling) on the net return per trade after fees, plus the 95% bootstrap range of
//!   the mean return the leaderboard already computes (`leaderboard.rs`).
//! - A lane with fewer than `minTrades` trades is exploring and keeps at least the floor, so it keeps getting trades.
//! - A clear loser (range upper end below 0 after `minTrades` trades) drops to the floor; in one market mode it is paused for that
//!   mode (one probe trade a day). The existing auto-pause still pauses the lane everywhere.
//! - A clear winner (range lower end above 0) gets the full size.
//! - The weight scales the lane's position size (never above its configured size) and its open positions.
//! - Correlation guard: lanes that keep buying the same coins share one allocation, and the lanes of a group together never hold
//!   more than the largest configured trade size in one coin.
//!
//! Everything here is a number that changes how big and how many PAPER positions a lane may open. It never places a real order.

use crate::config::AllocatorCfg;
use crate::leaderboard::{self, Point};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub const MODES: [&str; 3] = ["hot", "normal", "cold"];
/// A lane's overall row (all market modes together).
pub const ALL: &str = "all";
/// Pseudo-trades of prior belief (the lane's overall mean, or 0 for a lane with no history).
const PRIOR_TRADES: f64 = 5.0;
/// Spread of one trade's return that the prior assumes (10%), until the lane's own trades say otherwise.
const PRIOR_SD: f64 = 0.10;
/// A sampled mean return per trade at or above this (3% after fees) earns the full size.
const TARGET_RET: f64 = 0.03;
/// Fewer trades than this (and no history to lean on): exactly the floor, no sampling yet.
const WARMUP_TRADES: u32 = 5;
/// A lane paused in one mode gets one probe trade after this long without a trade in that mode.
pub const RETEST_MS: i64 = 24 * 3_600_000;
/// Correlation guard: a lane needs this many distinct coins in the window, and at least this share of the smaller lane's coins
/// must also be bought by the other lane.
pub const CORR_MIN_COINS: usize = 10;
pub const CORR_OVERLAP: f64 = 0.6;
pub const CORR_WINDOW_MS: i64 = 14 * 86_400_000;
/// An exploring lane keeps at least this share of its open positions so its trades keep coming.
const EXPLORE_OPEN_SHARE: f64 = 0.5;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Weight {
    /// "all", "hot", "normal" or "cold".
    pub mode: String,
    /// 0 = no new entries, otherwise the floor up to 1.
    pub weight: f64,
    /// exploring, winning, unclear, losing, paused, probing or off.
    pub status: String,
    /// Plain words: "Exploring: 12 of 30 trades".
    pub reason: String,
    pub trades: u32,
    pub mean_ret_pct: f64,
    pub ci_low_pct: Option<f64>,
    pub ci_high_pct: Option<f64>,
    pub last_ts: i64,
    /// One sided p value of "the mean return is above 0", for judging all lanes together.
    #[serde(default)]
    pub p: Option<f64>,
    /// The range of this lane alone is above 0 (before the all lanes check).
    #[serde(default)]
    pub ahead: bool,
    /// The sampled weight, used when the lane is ahead but so many lanes were looked at that it could be luck.
    #[serde(default)]
    pub sampled: f64,
}

/// Complementary error function (Numerical Recipes), for one sided normal p values.
fn erfc(x: f64) -> f64 {
    let z = x.abs();
    let t = 1.0 / (1.0 + 0.5 * z);
    let poly = -z * z - 1.26551223 + t * (1.00002368 + t * (0.37409196 + t * (0.09678418 + t * (-0.18628806 + t * (0.27886807 + t * (-1.13520398 + t * (1.48851587 + t * (-0.82215223 + t * 0.17087277))))))));
    let r = t * poly.exp();
    if x >= 0.0 { r } else { 2.0 - r }
}

/// Replay stored returns of one lane in time order: before each trade the allocator sees only the earlier ones and picks a weight,
/// and the trade's return counts at that weight. Returns (sum of weight x return, sum of weights). The measure for comparing
/// settings: more return on the same trades.
pub fn replay(points: &[Point], cfg: &AllocatorCfg, seed: u64) -> (f64, f64) {
    let (mut got, mut used) = (0.0, 0.0);
    for t in 0..points.len() {
        let past = &points[..t];
        let w = weigh(&Input { mode: ALL, points: past, coins: &[], prior_mean: 0.0, prior_trades: 0, cfg, resamples: 200, now: points[t].ts, paused: None, seed: seed ^ t as u64 });
        got += w.weight * points[t].ret;
        used += w.weight;
    }
    (got, used)
}

/// A lane is only "winning" if it still stands out when every lane and market mode is judged together (Benjamini-Hochberg):
/// with about a hundred rows, a few always look good by luck. Losing and paused rows are left as they are.
pub fn family_check(rows: &mut BTreeMap<String, Vec<Weight>>) {
    let ps: Vec<f64> = rows.values().flatten().filter_map(|w| w.p).collect();
    let pass = crate::stats::benjamini_hochberg(&ps, 0.05);
    let cut = ps.iter().zip(&pass).filter(|(_, ok)| **ok).map(|(p, _)| *p).fold(f64::MIN, f64::max);
    for w in rows.values_mut().flatten().filter(|w| w.ahead) {
        let mode = mode_words(&w.mode);
        if w.p.is_some_and(|p| p <= cut) {
            w.status = "winning".into();
            w.weight = 1.0;
            w.reason = format!("Winning{mode}: CI above 0 ({:+.1}% or better per trade)", w.ci_low_pct.unwrap_or(0.0));
        } else {
            w.status = "unclear".into();
            w.weight = w.sampled;
            w.reason = format!("Unclear{mode}: ahead so far, but with this many lanes compared it could be luck");
        }
    }
}

// ------------------------------------------------------------------ Thompson sampling (pure)

/// splitmix64: a small seeded generator, so the same seed always gives the same draws.
fn splitmix(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// One standard normal draw (Box-Muller) from a seed.
pub fn normal_draw(seed: u64) -> f64 {
    let mut s = seed ^ 0xA5A5_5A5A_1234_5678;
    let u1 = ((splitmix(&mut s) >> 11) as f64 + 1.0) / ((1u64 << 53) as f64 + 1.0);
    let u2 = (splitmix(&mut s) >> 11) as f64 / (1u64 << 53) as f64;
    (-2.0 * u1.ln()).sqrt() * (2.0 * std::f64::consts::PI * u2).cos()
}

/// Posterior of the mean return per trade: a normal prior worth `PRIOR_TRADES` pseudo-trades around `prior_mean`, updated with the
/// lane's returns. Returns (mean, standard deviation of the mean).
pub fn posterior(rets: &[f64], prior_mean: f64) -> (f64, f64) {
    let n = rets.len() as f64;
    let xbar = if n > 0.0 { rets.iter().sum::<f64>() / n } else { 0.0 };
    let var = if n > 1.0 { rets.iter().map(|r| (r - xbar).powi(2)).sum::<f64>() / (n - 1.0) } else { 0.0 };
    let k = PRIOR_TRADES + n;
    let mean = (PRIOR_TRADES * prior_mean + n * xbar) / k;
    let pooled = ((PRIOR_TRADES * PRIOR_SD * PRIOR_SD + (n - 1.0).max(0.0) * var) / (PRIOR_TRADES + (n - 1.0).max(0.0))).sqrt();
    (mean, pooled / k.sqrt())
}

/// Trades weighted so that one `half_life` trades older counts half: (mean, spread, sum of weights, effective number of trades).
/// `rets` are in time order, oldest first.
pub fn discounted(rets: &[f64], half_life: u32) -> (f64, f64, f64, f64) {
    let n = rets.len();
    let w: Vec<f64> = (0..n).map(|i| 0.5f64.powf((n - 1 - i) as f64 / half_life.max(1) as f64)).collect();
    let sum: f64 = w.iter().sum();
    if sum <= 0.0 {
        return (0.0, 0.0, 0.0, 0.0);
    }
    let kish = sum * sum / w.iter().map(|x| x * x).sum::<f64>();
    let mean = w.iter().zip(rets).map(|(w, r)| w * r).sum::<f64>() / sum;
    let var = w.iter().zip(rets).map(|(w, r)| w * (r - mean).powi(2)).sum::<f64>() / sum * if kish > 1.0 { kish / (kish - 1.0) } else { 0.0 };
    (mean, var.sqrt(), sum, kish)
}

/// The same posterior with older trades forgotten: the lane's evidence is the discounted sum of weights, not the trade count.
pub fn posterior_discounted(rets: &[f64], prior_mean: f64, half_life: u32) -> (f64, f64) {
    let (xbar, sd, n, _) = discounted(rets, half_life);
    let k = PRIOR_TRADES + n;
    let mean = (PRIOR_TRADES * prior_mean + n * xbar) / k;
    let pooled = ((PRIOR_TRADES * PRIOR_SD * PRIOR_SD + (n - 1.0).max(0.0) * sd * sd) / (PRIOR_TRADES + (n - 1.0).max(0.0))).sqrt();
    (mean, pooled / k.sqrt())
}

/// One Thompson draw of the mean return per trade.
pub fn thompson_draw(rets: &[f64], prior_mean: f64, seed: u64) -> f64 {
    let (m, sd) = posterior(rets, prior_mean);
    m + sd * normal_draw(seed)
}

/// The floor of an exploring lane while the paper trades of the last 24 hours are under the soft daily goal: the shipped floor when the
/// goal is met, up to four times that (never above 25%) when there were no trades at all. A soft nudge to give new lanes more trades to
/// learn from; the size is still never above the configured size, and a losing lane is not touched.
pub fn catch_up_floor(floor: f64, gap: f64) -> f64 {
    let g = if gap.is_finite() { gap.clamp(0.0, 1.0) } else { 0.0 };
    (floor * (1.0 + 3.0 * g)).min(0.25).max(floor)
}

/// How far the last 24 hours are under the goal: 0 when met, 1 when there were no trades.
pub fn target_gap(trades_24h: u32, target: u32) -> f64 {
    if target == 0 {
        return 0.0;
    }
    (1.0 - trades_24h as f64 / target as f64).clamp(0.0, 1.0)
}

/// A sampled mean return as a weight: 0 and below is the floor, `TARGET_RET` and above is 1.
pub fn draw_to_weight(theta: f64, floor: f64) -> f64 {
    (theta / TARGET_RET).clamp(floor, 1.0)
}

/// A seed from the lane, the mode and its trades, so a weight is the same for the same trades and changes with each new trade.
pub fn seed_of(lane: &str, mode: &str, pts: &[Point]) -> u64 {
    let mut h: u64 = 0xCBF2_9CE4_8422_2325;
    for b in lane.bytes().chain(std::iter::once(b'|')).chain(mode.bytes()) {
        h = (h ^ b as u64).wrapping_mul(0x0000_0100_0000_01B3);
    }
    h ^ (pts.len() as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ ((pts.iter().map(|p| p.ret).sum::<f64>() * 1e9) as i64 as u64)
}

pub struct Input<'a> {
    pub mode: &'a str,
    pub points: &'a [Point],
    /// The coin of each point, in the same order: trades on one coin count as one piece of evidence. Empty = each its own.
    pub coins: &'a [&'a str],
    /// The lane's overall mean return and trade count (what a mode row leans on while it has few trades of its own).
    pub prior_mean: f64,
    pub prior_trades: u32,
    pub cfg: &'a AllocatorCfg,
    pub resamples: u32,
    pub now: i64,
    /// The note of the existing auto-pause, when the lane is paused everywhere.
    pub paused: Option<&'a str>,
    pub seed: u64,
}

fn mode_words(mode: &str) -> String {
    if mode == ALL { String::new() } else { format!(" in {mode} mode") }
}

/// The weight of one lane in one mode.
pub fn weigh(i: &Input) -> Weight {
    let floor = (i.cfg.exploration_floor_pct / 100.0).clamp(0.0, 1.0);
    let min = i.cfg.min_trades;
    let n = i.points.len() as u32;
    let last_ts = i.points.iter().map(|p| p.ts).max().unwrap_or(0);
    let mut b = leaderboard::board(i.points, min, i.resamples);
    let half = i.cfg.half_life_trades;
    let mut rets: Vec<f64> = i.points.iter().map(|p| p.ret).collect();
    let by_coin: Vec<(&str, f64)> = if i.coins.len() == rets.len() { i.coins.iter().copied().zip(rets.iter().copied()).collect() } else { vec![] };
    // None means "not proven", never a pass: too few trades or coins, or no variation to judge by
    let mut p = if by_coin.is_empty() { crate::stats::t_p(&rets) } else { crate::stats::cluster_t_p(&by_coin) };
    if !by_coin.is_empty() && b.ci_low_pct.is_some() {
        // the range draws whole coins
        let range = crate::stats::cluster_bootstrap_mean_ci(&by_coin, i.resamples.max(100), i.seed);
        b.ci_low_pct = range.map(|r| r.1 * 100.0);
        b.ci_high_pct = range.map(|r| r.2 * 100.0);
    }
    let mut draw = thompson_draw(&rets, i.prior_mean, i.seed);
    if half > 0 && n >= 2 {
        // forgetting: the order matters, and both the sampling and the winning or losing range use the discounted evidence
        let mut by_time: Vec<&Point> = i.points.iter().collect();
        by_time.sort_by_key(|p| p.ts);
        rets = by_time.iter().map(|p| p.ret).collect();
        let (m, sd) = posterior_discounted(&rets, i.prior_mean, half);
        draw = m + sd * normal_draw(i.seed);
        let (mean, sd, _, kish) = discounted(&rets, half);
        let coins = if by_coin.is_empty() { rets.len() } else { i.coins.iter().collect::<BTreeSet<_>>().len() };
        p = None;
        if b.ci_low_pct.is_some() && kish > 1.0 {
            let se = sd / kish.min(coins as f64).max(1.0).sqrt();
            b.mean_ret_pct = mean * 100.0;
            b.ci_low_pct = Some((mean - 1.96 * se) * 100.0);
            b.ci_high_pct = Some((mean + 1.96 * se) * 100.0);
            // normal approximation: a verdict needs `min` trades, and at least `MIN_CLUSTERS` coins
            if se > 1e-12 && coins >= crate::stats::MIN_CLUSTERS {
                p = Some(0.5 * erfc(mean / se / std::f64::consts::SQRT_2));
            }
        }
    }
    let mk = |weight: f64, status: &str, reason: String| Weight { mode: i.mode.to_string(), weight, status: status.into(), reason, trades: n, mean_ret_pct: b.mean_ret_pct, ci_low_pct: b.ci_low_pct, ci_high_pct: b.ci_high_pct, last_ts, p, ahead: false, sampled: 0.0 };
    if let Some(note) = i.paused {
        // a paused lane stays in the family: dropping the known losers would make the others pass more easily
        let short = note.split(':').next().unwrap_or("").trim();
        return mk(0.0, "paused", format!("Paused: losing ({short})"));
    }
    if n < min {
        let w = if n < WARMUP_TRADES && i.prior_trades < WARMUP_TRADES { floor } else { draw_to_weight(draw, floor) };
        return mk(w, "exploring", format!("Exploring{}: {n} of {min} trades", mode_words(i.mode)));
    }
    let sampled = draw_to_weight(draw, floor);
    let mut w = match (b.ci_low_pct, b.ci_high_pct) {
        (Some(lo), _) if lo > 0.0 => mk(1.0, "winning", format!("Winning{}: CI above 0 ({lo:+.1}% or better per trade)", mode_words(i.mode))),
        (_, Some(hi)) if hi < 0.0 => {
            if i.mode != ALL && i.now - last_ts < RETEST_MS {
                mk(0.0, "paused", format!("Paused{}: losing (CI below 0 after {n} trades)", mode_words(i.mode)))
            } else if i.mode != ALL {
                mk(floor, "probing", format!("Testing again{}: one trade after a day paused", mode_words(i.mode)))
            } else {
                mk(floor, "losing", format!("Losing: CI below 0 after {n} trades, held at the floor"))
            }
        }
        _ => mk(sampled, "unclear", format!("Unclear{}: CI includes 0, sized by sampling", mode_words(i.mode))),
    };
    (w.ahead, w.sampled) = (w.status == "winning", sampled);
    w
}

// ------------------------------------------------------------------ size and open positions (pure)

/// The smallest paper size that passes the fee gate (a fee over 1% of the size is refused), rounded up to 0.001 SOL.
pub fn min_viable_size(fee_sol: f64) -> f64 {
    ((fee_sol / 0.01) * 1.05 * 1000.0).ceil() / 1000.0
}

/// The size a lane trades: the configured size times the weight, never below the smallest size that passes the fee gate, and
/// never above the configured size.
pub fn sized(base: f64, weight: f64, min_viable: f64) -> f64 {
    if weight <= 0.0 || !base.is_finite() || base <= 0.0 {
        return 0.0;
    }
    let s = (base * weight.min(1.0)).max(min_viable.min(base)).min(base);
    (s * 1e9).round() / 1e9
}

/// Open positions a lane may hold: its normal limit times the weight, at least 1 while it trades. An exploring lane keeps at least
/// half its slots so its trades keep coming.
pub fn open_limit(normal: usize, weight: f64, exploring: bool) -> usize {
    if weight <= 0.0 {
        return 0;
    }
    let by_weight = (normal as f64 * weight.min(1.0)).round() as usize;
    let keep = if exploring { (normal as f64 * EXPLORE_OPEN_SHARE).ceil() as usize } else { 0 };
    by_weight.max(keep).clamp(1, normal.max(1))
}

// ------------------------------------------------------------------ correlation guard (pure)

/// Groups of lanes that keep buying the same coins. `entries` is (lane, coin) for recent entries.
pub fn corr_groups(entries: &[(String, String)]) -> Vec<Vec<String>> {
    let mut sets: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for (l, m) in entries {
        sets.entry(l.as_str()).or_default().insert(m.as_str());
    }
    let lanes: Vec<&str> = sets.iter().filter(|(_, s)| s.len() >= CORR_MIN_COINS).map(|(l, _)| *l).collect();
    let mut parent: Vec<usize> = (0..lanes.len()).collect();
    fn find(p: &mut Vec<usize>, x: usize) -> usize {
        if p[x] != x {
            let r = find(p, p[x]);
            p[x] = r;
        }
        p[x]
    }
    for a in 0..lanes.len() {
        for b in a + 1..lanes.len() {
            let (sa, sb) = (&sets[lanes[a]], &sets[lanes[b]]);
            let inter = sa.intersection(sb).count() as f64;
            if inter / sa.len().min(sb.len()) as f64 >= CORR_OVERLAP {
                let (ra, rb) = (find(&mut parent, a), find(&mut parent, b));
                if ra != rb {
                    parent[rb.max(ra)] = ra.min(rb);
                }
            }
        }
    }
    let mut by_root: BTreeMap<usize, Vec<String>> = BTreeMap::new();
    for i in 0..lanes.len() {
        let r = find(&mut parent, i);
        by_root.entry(r).or_default().push(lanes[i].to_string());
    }
    by_root.into_values().filter(|g| g.len() >= 2).collect()
}

/// A lane's share of its group's allocation: the group together gets what its best lane would get alone, split in proportion to the
/// weights. A paused lane (0) stays 0; a lane that was at or above the floor never goes below it.
pub fn shared_weight(lane: &str, weights: &BTreeMap<String, f64>, groups: &[Vec<String>], floor: f64) -> f64 {
    let w = weights.get(lane).copied().unwrap_or(floor);
    if w <= 0.0 {
        return 0.0;
    }
    let Some(g) = groups.iter().find(|g| g.iter().any(|l| l == lane)) else { return w };
    let ws: Vec<f64> = g.iter().map(|l| weights.get(l).copied().unwrap_or(floor)).collect();
    let sum: f64 = ws.iter().sum();
    let max = ws.iter().cloned().fold(0.0, f64::max);
    if sum <= 0.0 {
        return w;
    }
    (w * max / sum).max(floor.min(w))
}

// ------------------------------------------------------------------ the view the app shows

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct ModeWeight {
    pub mode: String,
    pub weight: f64,
    pub status: String,
    pub reason: String,
    pub trades: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct AllocRow {
    pub lane: String,
    pub name: String,
    /// The weight in the current market mode after sharing with correlated lanes.
    pub weight: f64,
    pub size_sol: f64,
    pub max_open: u32,
    pub status: String,
    pub reason: String,
    pub trades: u32,
    pub ci_low_pct: Option<f64>,
    pub ci_high_pct: Option<f64>,
    pub by_mode: Vec<ModeWeight>,
    /// Names of the lanes that keep buying the same coins and share this lane's allocation.
    pub shared_with: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct Champion {
    pub lane: String,
    pub name: String,
    /// True when the lane has the trades to be judged; false is "leading so far".
    pub proven: bool,
    pub trades: u32,
    pub win_rate_pct: f64,
    pub net_pnl_sol: f64,
    pub mean_ret_pct: f64,
    pub ci_low_pct: Option<f64>,
    pub ci_high_pct: Option<f64>,
    pub profit_factor: Option<f64>,
    pub weight: f64,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct AllocView {
    pub enabled: bool,
    pub floor_pct: f64,
    pub min_trades: u32,
    /// 0 = every trade weighed the same.
    #[serde(default)]
    pub half_life_trades: u32,
    /// The market mode the weights shown are for.
    pub mode: String,
    pub champion: Option<Champion>,
    pub rows: Vec<AllocRow>,
}

/// The lane with the highest lower end of the 95% range (among lanes with enough trades; else the best so far, marked unproven).
pub fn pick_champion(cands: &[(String, String, leaderboard::Board, f64)], min_trades: u32) -> Option<Champion> {
    let best = |need: u32| {
        cands
            .iter()
            .filter(|(_, _, b, _)| b.trades >= need && b.ci_low_pct.is_some())
            .max_by(|x, y| x.2.ci_low_pct.partial_cmp(&y.2.ci_low_pct).unwrap_or(std::cmp::Ordering::Equal).then(x.2.net_pnl_sol.partial_cmp(&y.2.net_pnl_sol).unwrap_or(std::cmp::Ordering::Equal)).then(y.0.cmp(&x.0)))
    };
    let (proven, c) = match best(min_trades) {
        Some(c) => (true, c),
        None => (false, best(10)?),
    };
    let b = &c.2;
    let text = if proven {
        format!("Best lower end of the 95% range of the mean return: {:+.1}% per trade after {} trades.", b.ci_low_pct.unwrap_or(0.0), b.trades)
    } else {
        format!("Leading so far, not proven: {} trades, fewer than the {} needed for a verdict.", b.trades, min_trades)
    };
    Some(Champion { lane: c.0.clone(), name: c.1.clone(), proven, trades: b.trades, win_rate_pct: b.win_rate_pct, net_pnl_sol: b.net_pnl_sol, mean_ret_pct: b.mean_ret_pct, ci_low_pct: b.ci_low_pct, ci_high_pct: b.ci_high_pct, profit_factor: b.profit_factor, weight: c.3, text })
}

/// What changed in a lane's weight, in plain words, or None when it did not move enough to mention.
pub fn change_text(lane: &str, old: &Weight, new: &Weight) -> Option<String> {
    if old.status != new.status {
        return Some(format!("{lane}: {} to {} (weight {:.0}% to {:.0}%)", old.status, new.status, old.weight * 100.0, new.weight * 100.0));
    }
    if (old.weight - new.weight).abs() >= 0.25 {
        return Some(format!("{lane}: weight {:.0}% to {:.0}% ({})", old.weight * 100.0, new.weight * 100.0, new.reason));
    }
    None
}

// ------------------------------------------------------------------ the Trader side

use crate::lab::LaneLive;
use crate::trader::Trader;

#[derive(Debug, Clone, Default)]
pub struct AllocState {
    pub cfg: AllocatorCfg,
    /// lane -> [all, hot, normal, cold]
    pub rows: BTreeMap<String, Vec<Weight>>,
    pub groups: Vec<Vec<String>>,
    /// Weight changes since the last weekly note: (time, text).
    pub changes: Vec<(i64, String)>,
    /// Paper trades of the last 24 hours (all real lanes) as last counted, and when: the soft daily goal reads it.
    pub tpd_cache: (i64, u32),
    /// The user switched the volume goal off (Settings, Learning): neither the allocator nudge nor the exploration budget runs.
    pub goal_off: bool,
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// The user's choices in Settings > Strategy Lab > Allocator (kv `alloc.settings`), over the shipped config.
pub fn load_cfg(db: &crate::db::Db, base: &AllocatorCfg) -> AllocatorCfg {
    let mut c = base.clone();
    if let Some(v) = db.kv_get("alloc.settings").and_then(|j| serde_json::from_str::<serde_json::Value>(&j).ok()) {
        if let Some(b) = v["enabled"].as_bool() {
            c.enabled = b;
        }
        if let Some(f) = v["floor"].as_f64() {
            c.exploration_floor_pct = f;
        }
        if let Some(m) = v["min"].as_u64() {
            c.min_trades = m as u32;
        }
        if let Some(h) = v["halfLife"].as_u64() {
            c.half_life_trades = h as u32;
        }
        if c.check().is_err() {
            return base.clone();
        }
    }
    c
}

impl Trader {
    /// Lanes the allocator steers: the strategy lanes and the sprint lane. The baseline momentum lane (it feeds the learning loop)
    /// and the learning test lanes are not touched.
    pub fn alloc_applies(&self, style: &str) -> bool {
        let st = &self.cfg.strategies;
        self.alloc.lock().unwrap().cfg.enabled && style != crate::learning::MAIN_LANE && !crate::learning::is_shadow(style) && !st.is_control(style) && (st.styles().iter().any(|s| s == style) || style == self.cfg.sprint.style)
    }

    pub fn alloc_lanes(&self) -> Vec<String> {
        self.lanes.iter().map(|l| l.style.clone()).filter(|s| s != crate::learning::MAIN_LANE && !crate::learning::is_shadow(s) && !self.cfg.strategies.is_control(s) && (self.cfg.strategies.styles().iter().any(|x| x == s) || *s == self.cfg.sprint.style)).collect()
    }

    pub fn alloc_cfg(&self) -> AllocatorCfg {
        self.alloc.lock().unwrap().cfg.clone()
    }

    /// Smallest paper size that passes the fee gate with the current fee model.
    pub fn alloc_min_viable(&self) -> f64 {
        min_viable_size(self.fee_gate_sol())
    }

    fn alloc_load_points(&self, lane: &str) -> Vec<(Point, String, String)> {
        self.db.with_conn(|c| {
            let mut st = match c.prepare("SELECT ts,pnl_sol,ret,mode,mint FROM alloc_trades WHERE lane=? ORDER BY ts,pos_id") {
                Ok(s) => s,
                Err(_) => return vec![],
            };
            st.query_map([lane], |r| Ok((Point { ts: r.get(0)?, pnl_sol: r.get(1)?, ret: r.get(2)? }, r.get::<_, String>(3)?, r.get::<_, String>(4)?))).map(|it| it.flatten().collect()).unwrap_or_default()
        })
    }

    /// Compute the four rows of a lane from its recorded trades.
    pub fn alloc_rows_for(&self, lane: &str, cfg: &AllocatorCfg, now: i64) -> Vec<Weight> {
        let all = self.alloc_load_points(lane);
        let rs = self.cfg.learning.bootstrap_resamples.min(1500);
        let paused = self.lane_pause_note(lane);
        let pts_all: Vec<Point> = all.iter().map(|(p, _, _)| *p).collect();
        let coins_all: Vec<&str> = all.iter().map(|(_, _, c)| c.as_str()).collect();
        let overall_mean = crate::stats::mean(&pts_all.iter().map(|p| p.ret).collect::<Vec<_>>());
        let mut out = vec![weigh(&Input { mode: ALL, points: &pts_all, coins: &coins_all, prior_mean: 0.0, prior_trades: 0, cfg, resamples: rs, now, paused: paused.as_deref(), seed: seed_of(lane, ALL, &pts_all) })];
        for m in MODES {
            let pts: Vec<Point> = all.iter().filter(|(_, md, _)| md == m).map(|(p, _, _)| *p).collect();
            let coins: Vec<&str> = all.iter().filter(|(_, md, _)| md == m).map(|(_, _, c)| c.as_str()).collect();
            out.push(weigh(&Input { mode: m, points: &pts, coins: &coins, prior_mean: overall_mean, prior_trades: pts_all.len() as u32, cfg, resamples: rs, now, paused: paused.as_deref(), seed: seed_of(lane, m, &pts) }));
        }
        out
    }

    /// Recompute one lane after its trade closed (or the settings changed). Logs and remembers a change in the lane's status.
    pub fn alloc_update_lane(&self, lane: &str, now: i64) {
        let cfg = self.alloc_cfg();
        let rows = self.alloc_rows_for(lane, &cfg, now);
        let (old, new) = {
            let mut g = self.alloc.lock().unwrap();
            let old = g.rows.clone();
            g.rows.insert(lane.to_string(), rows);
            family_check(&mut g.rows);
            (old, g.rows.clone())
        };
        // one lane's result can change the verdict on another, so every lane that had rows is compared
        {
            let mut notes = vec![];
            for (lane, rows) in &new {
                let Some(before) = old.get(lane) else { continue };
                for (o, n) in before.iter().zip(rows.iter()) {
                    if let Some(t) = change_text(&if o.mode == ALL { lane.to_string() } else { format!("{lane} ({})", o.mode) }, o, n) {
                        notes.push(t);
                    }
                }
            }
            if !notes.is_empty() {
                let mut g = self.alloc.lock().unwrap();
                for t in notes {
                    self.hub.log(format!("ALLOCATOR {t}"));
                    g.changes.push((now, t));
                }
                let keep = g.changes.len().saturating_sub(300);
                g.changes.drain(..keep);
                let j = serde_json::to_string(&g.changes).unwrap_or_default();
                drop(g);
                self.db.kv_set("alloc.changes", &j);
            }
        }
        self.alloc_save();
    }

    fn alloc_save(&self) {
        let (rows, groups) = {
            let g = self.alloc.lock().unwrap();
            (serde_json::to_string(&g.rows).unwrap_or_default(), serde_json::to_string(&g.groups).unwrap_or_default())
        };
        self.db.kv_set("alloc.rows", &rows);
        self.db.kv_set("alloc.groups", &groups);
        self.db.kv_set("alloc.memory_lines", &serde_json::to_string(&self.alloc_memory_lines(now_ms())).unwrap_or_default());
    }

    /// Fill the allocator tables from older closed trades the first time (so a lane with history is judged at once), then rows for
    /// every lane. Called when the trader starts.
    pub fn alloc_rebuild_all(&self, now: i64) {
        if self.db.kv_get("alloc.backfilled").is_none() {
            for p in self.db.closed_trades_all() {
                if p.size_sol <= 0.0 {
                    continue;
                }
                let mode = self.learner.features_of(p.id).map(|f| f.market_mode).filter(|m| MODES.contains(&m.as_str())).unwrap_or_default();
                self.alloc_store_trade(p.id, &p.lane, &p.mint, &mode, p.exit_ms.unwrap_or(p.entry_ms), p.pnl_sol, p.pnl_sol / p.size_sol);
            }
            let rows: Vec<(i64, String, String, i64)> = self.db.with_conn(|c| c.prepare("SELECT id,lane,mint,entry_ms FROM positions WHERE size_sol>0 AND state<>'FAILED'").ok().map(|mut s| s.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).map(|it| it.flatten().collect()).unwrap_or_default()).unwrap_or_default());
            for (id, lane, mint, ts) in rows {
                self.alloc_store_entry(id, &lane, &mint, ts);
            }
            self.db.kv_set("alloc.backfilled", &now.to_string());
        }
        {
            let saved: BTreeMap<String, Vec<Weight>> = self.db.kv_get("alloc.rows").and_then(|j| serde_json::from_str(&j).ok()).unwrap_or_default();
            let changes: Vec<(i64, String)> = self.db.kv_get("alloc.changes").and_then(|j| serde_json::from_str(&j).ok()).unwrap_or_default();
            let mut g = self.alloc.lock().unwrap();
            g.rows = saved;
            g.changes = changes;
        }
        let cfg = self.alloc_cfg();
        for lane in self.alloc_lanes() {
            let rows = self.alloc_rows_for(&lane, &cfg, now);
            self.alloc.lock().unwrap().rows.insert(lane, rows);
        }
        family_check(&mut self.alloc.lock().unwrap().rows);
        self.alloc_refresh_groups(now);
    }

    pub(crate) fn alloc_store_trade(&self, pos_id: i64, lane: &str, mint: &str, mode: &str, ts: i64, pnl: f64, ret: f64) {
        self.db.with_conn(|c| c.execute("INSERT OR REPLACE INTO alloc_trades(pos_id,lane,mint,mode,ts,pnl_sol,ret) VALUES(?,?,?,?,?,?,?)", rusqlite::params![pos_id, lane, mint, mode, ts, pnl, ret]).ok());
    }

    pub(crate) fn alloc_store_entry(&self, pos_id: i64, lane: &str, mint: &str, ts: i64) {
        self.db.with_conn(|c| c.execute("INSERT OR REPLACE INTO alloc_entries(pos_id,lane,mint,ts) VALUES(?,?,?,?)", rusqlite::params![pos_id, lane, mint, ts]).ok());
    }

    /// A paper buy filled: remember (lane, coin) for the correlation guard.
    pub fn alloc_on_entry(&self, pos_id: i64, lane: &str, mint: &str, now: i64) {
        if self.alloc_lanes().iter().any(|l| l == lane) {
            self.alloc_store_entry(pos_id, lane, mint, now);
        }
    }

    /// A paper trade closed: record it with the market mode it was entered in, and update the lane's weights at once.
    pub fn alloc_on_close(&self, pos: &crate::position::Position, now: i64) {
        if !self.alloc_lanes().iter().any(|l| *l == pos.lane) || pos.size_sol <= 0.0 {
            return;
        }
        let mode = self.learner.features_of(pos.id).map(|f| f.market_mode).filter(|m| MODES.contains(&m.as_str())).unwrap_or_else(|| self.market_mode().name().to_string());
        self.alloc_store_trade(pos.id, &pos.lane, &pos.mint, &mode, pos.exit_ms.unwrap_or(now), pos.pnl_sol, pos.pnl_sol / pos.size_sol);
        self.alloc_update_lane(&pos.lane, now);
    }

    /// Recompute the groups of lanes that keep buying the same coins (from the entries of the last 14 days).
    pub fn alloc_refresh_groups(&self, now: i64) {
        let entries: Vec<(String, String)> = self.db.with_conn(|c| c.prepare("SELECT lane,mint FROM alloc_entries WHERE ts>=? ORDER BY ts").ok().map(|mut s| s.query_map([now - CORR_WINDOW_MS], |r| Ok((r.get(0)?, r.get(1)?))).map(|it| it.flatten().collect()).unwrap_or_default()).unwrap_or_default());
        let groups = corr_groups(&entries);
        let changed = {
            let mut g = self.alloc.lock().unwrap();
            let ch = g.groups != groups;
            g.groups = groups;
            ch
        };
        if changed {
            self.alloc_save();
        }
    }

    /// Change one allocator setting from the app: `enabled` on/off, `floor` percent, `min` trades. Saved, applied at once.
    pub fn alloc_set(&self, key: &str, val: &str) -> Result<(), String> {
        let mut c = self.alloc_cfg();
        match key {
            "enabled" => c.enabled = val == "on",
            "floor" => c.exploration_floor_pct = val.parse::<f64>().map_err(|_| "the floor is a number of percent".to_string())?,
            "min" => c.min_trades = val.parse::<u32>().map_err(|_| "the minimum trades is a whole number".to_string())?,
            "halfLife" => c.half_life_trades = val.parse::<u32>().map_err(|_| "the half life is a whole number of trades".to_string())?,
            _ => return Err("the setting is enabled, floor, min or halfLife".into()),
        }
        c.check()?;
        // only what the user changed is saved, so the other values keep following config.json
        let mut saved: serde_json::Value = self.db.kv_get("alloc.settings").and_then(|j| serde_json::from_str(&j).ok()).unwrap_or_else(|| serde_json::json!({}));
        match key {
            "enabled" => saved["enabled"] = serde_json::json!(c.enabled),
            "floor" => saved["floor"] = serde_json::json!(c.exploration_floor_pct),
            "halfLife" => saved["halfLife"] = serde_json::json!(c.half_life_trades),
            _ => saved["min"] = serde_json::json!(c.min_trades),
        }
        self.db.kv_set("alloc.settings", &saved.to_string());
        self.alloc.lock().unwrap().cfg = c;
        let now = now_ms();
        for lane in self.alloc_lanes() {
            self.alloc_update_lane(&lane, now);
        }
        Ok(())
    }

    pub fn alloc_row_now(&self, lane: &str, mode: &str) -> Option<Weight> {
        self.alloc.lock().unwrap().rows.get(lane).and_then(|r| r.iter().find(|w| w.mode == mode).cloned())
    }

    /// The weight this lane trades with right now (current market mode, shared with correlated lanes). 1 for lanes the allocator
    /// does not steer.
    pub fn alloc_weight(&self, style: &str) -> f64 {
        if !self.alloc_applies(style) {
            return 1.0;
        }
        let mode = self.market_mode().name();
        let (cfg, groups) = {
            let g = self.alloc.lock().unwrap();
            (g.cfg.clone(), g.groups.clone())
        };
        let floor = cfg.exploration_floor_pct / 100.0;
        let mut ws: BTreeMap<String, f64> = BTreeMap::new();
        if let Some(g) = groups.iter().find(|g| g.iter().any(|l| l == style)) {
            for l in g {
                ws.insert(l.clone(), self.alloc_row_now(l, mode).map(|w| w.weight).unwrap_or(floor));
            }
        }
        ws.insert(style.to_string(), self.alloc_row_now(style, mode).map(|w| w.weight).unwrap_or(floor));
        let w = shared_weight(style, &ws, &groups, floor);
        // the soft daily goal: an exploring lane gets a bigger floor while the paper trades of the last day are under the target
        if w > 0.0 && self.volume_goal_on() && self.alloc_exploring(style) {
            let gap = target_gap(self.trades_24h(now_ms()), self.target_trades_per_day());
            if gap > 0.0 {
                return w.max(catch_up_floor(floor, gap));
            }
        }
        w
    }

    /// The volume goal (the allocator nudge and the exploration budget) works in paper mode only, and only while it is switched on.
    pub fn volume_goal_on(&self) -> bool {
        self.cfg.mode == crate::config::Mode::Paper && self.cfg.learning.explore.enabled && !self.alloc.lock().unwrap().goal_off
    }

    pub fn set_explore_enabled(&self, on: bool) {
        self.db.kv_set("explore.off", if on { "0" } else { "1" });
        self.alloc.lock().unwrap().goal_off = !on;
    }

    /// Paper trades of the last 24 hours across the real lanes (counted at most once a minute).
    pub fn trades_24h(&self, now: i64) -> u32 {
        {
            let g = self.alloc.lock().unwrap();
            if g.tpd_cache.0 > 0 && now - g.tpd_cache.0 < 60_000 {
                return g.tpd_cache.1;
            }
        }
        let n: u32 = self.db.trades_by_lane_since(now - 86_400_000).into_iter().filter(|(l, _, _)| !crate::learning::is_shadow(l) && l != crate::learning::SHADOW_LANE && !self.is_learning_lane(l)).map(|(_, n, _)| n).sum();
        self.alloc.lock().unwrap().tpd_cache = (now, n);
        n
    }

    /// The soft goal for paper trades per day, all lanes together (Settings, or config `learning.explore.targetTradesPerDay`).
    /// Nothing about the live gate or any risk limit reads it.
    pub fn target_trades_per_day(&self) -> u32 {
        self.db.kv_get("explore.target").and_then(|v| v.parse::<u32>().ok()).filter(|n| (1..=500).contains(n)).unwrap_or(self.cfg.learning.explore.target_trades_per_day)
    }

    pub fn set_target_trades_per_day(&self, n: u32) -> Result<(), String> {
        if !(1..=500).contains(&n) {
            return Err("The target is between 1 and 500 trades a day. It is a soft goal, not a limit.".into());
        }
        self.db.kv_set("explore.target", &n.to_string());
        Ok(())
    }

    /// The lanes that may open a trade right now: on, not paused by the auto-pause or the market mode, and not at weight 0.
    pub fn active_lanes(&self) -> Vec<String> {
        self.lanes
            .iter()
            .map(|l| l.style.clone())
            .filter(|s| !crate::learning::is_shadow(s) && s != crate::learning::SHADOW_LANE && !self.cfg.strategies.is_control(s))
            .filter(|s| self.lane_enabled(s) && self.lane_pause_note(s).is_none() && !self.mode_pauses(s) && (!self.alloc_applies(s) || self.alloc_weight(s) > 0.0))
            .collect()
    }

    /// The paper exploration budget (SPEC 6h): lets the learning loop loosen the most-blocking gate of a lane that made no trade for hours.
    /// Paper only, within the 20% bounds, never Scam Shield, sizes or loss limits.
    pub fn explore_tick(&self, now: i64) -> u32 {
        if !self.volume_goal_on() || self.is_killed() || self.is_updating() {
            return 0;
        }
        let fx = self.learner.explore_tick(now, &self.active_lanes(), self.trades_24h(now), self.target_trades_per_day());
        let n = fx.iter().filter(|e| matches!(e, crate::learning::Effect::SetLane(..))).count() as u32;
        self.apply_effects(fx);
        if n > 0 {
            crate::vault::on_lessons_changed(&self.db, now);
        }
        n
    }

    /// Is the lane exploring in the current mode (it keeps its open slots)? A lane that is a clear loser overall does not keep them.
    fn alloc_exploring(&self, style: &str) -> bool {
        let now = self.alloc_row_now(style, self.market_mode().name()).map(|w| w.status == "exploring").unwrap_or(true);
        now && self.alloc_row_now(style, ALL).map(|w| w.status != "losing" && w.status != "paused").unwrap_or(true)
    }

    /// The open-position limit the allocator allows (None when it does not steer the lane).
    pub fn alloc_open_limit(&self, style: &str, normal: usize) -> Option<usize> {
        if !self.alloc_applies(style) {
            return None;
        }
        let exploring = self.alloc_exploring(style);
        let mut l = open_limit(normal, self.alloc_weight(style), exploring);
        // the soft daily goal: with fewer than half the goal's trades in the last day, an exploring lane may use all its normal slots
        // (the size is still the allocator's, the market mode's halving still applies on top)
        if exploring && self.volume_goal_on() && target_gap(self.trades_24h(now_ms()), self.target_trades_per_day()) >= 0.5 {
            l = l.max(normal);
        }
        Some(l)
    }

    /// The paper size after the weight (never above `size`, never below the smallest size that passes the fee gate).
    pub fn alloc_size(&self, style: &str, size: f64) -> f64 {
        if !self.alloc_applies(style) {
            return size;
        }
        sized(size, self.alloc_weight(style), self.alloc_min_viable())
    }

    /// Correlation guard: lanes of one group together never hold more than the largest configured trade in one coin. Returns the
    /// size the lane may still buy (at most `size`), or 0 when the coin is full.
    pub fn alloc_coin_room(&self, style: &str, mint: &str, size: f64) -> f64 {
        let group = {
            let g = self.alloc.lock().unwrap();
            if !g.cfg.enabled {
                return size;
            }
            g.groups.iter().find(|g| g.iter().any(|l| l == style)).cloned()
        };
        let Some(group) = group else { return size };
        let held = self.coin_exposure(&group, mint, style);
        let room = (self.cfg.risk.max_trade_sol - held).max(0.0);
        let s = size.min(room);
        if s < self.alloc_min_viable().min(size) { 0.0 } else { (s * 1e9).round() / 1e9 }
    }

    /// Plain-text lines for Memory.md.
    pub fn alloc_memory_lines(&self, now: i64) -> Vec<String> {
        let g = self.alloc.lock().unwrap();
        let mut out = vec![];
        let mut winners = vec![];
        let mut losers = vec![];
        let mut exploring = 0;
        for (lane, rows) in &g.rows {
            let all = &rows[0];
            match all.status.as_str() {
                "winning" => winners.push(format!("{lane} ({:+.1}% per trade or better)", all.ci_low_pct.unwrap_or(0.0))),
                "losing" | "paused" => losers.push(lane.clone()),
                "exploring" => exploring += 1,
                _ => {}
            }
            for r in rows.iter().skip(1) {
                if r.status == "paused" || r.status == "probing" {
                    out.push(format!("{lane} is paused in {} mode: {}", r.mode, r.reason));
                }
                if r.status == "winning" && all.status != "winning" {
                    out.push(format!("{lane} is winning in {} mode only ({:+.1}% per trade or better)", r.mode, r.ci_low_pct.unwrap_or(0.0)));
                }
            }
        }
        out.insert(0, format!("Strategy allocator ({}): {} lane(s) winning{}, {} losing or paused{}, {exploring} still exploring. Weights set at {}.", if g.cfg.enabled { "on" } else { "off" }, winners.len(), if winners.is_empty() { String::new() } else { format!(" ({})", winners.join(", ")) }, losers.len(), if losers.is_empty() { String::new() } else { format!(" ({})", losers.join(", ")) }, crate::timefmt::date_local(now)));
        for grp in &g.groups {
            out.push(format!("Lanes that keep buying the same coins and share one allocation: {}", grp.join(", ")));
        }
        out
    }

    /// The allocator card and the weight table for the app, built with the lane leaderboard rows.
    pub fn alloc_view(&self, lanes: &[LaneLive]) -> AllocView {
        let (cfg, groups) = {
            let g = self.alloc.lock().unwrap();
            (g.cfg.clone(), g.groups.clone())
        };
        let mode = self.market_mode().name();
        let name_of = |l: &str| lanes.iter().find(|x| x.lane == l).map(|x| x.name.clone()).unwrap_or_else(|| l.to_string());
        let mut rows = vec![];
        let mut cands = vec![];
        for l in lanes {
            if !self.alloc_lanes().iter().any(|x| *x == l.lane) {
                continue;
            }
            let Some(now_row) = self.alloc_row_now(&l.lane, mode) else { continue };
            let all_row = self.alloc_row_now(&l.lane, ALL).unwrap_or_else(|| now_row.clone());
            let weight = if cfg.enabled { self.alloc_weight(&l.lane) } else { 1.0 };
            let lane_size = self.cfg.strategies.fixed_size_for(&l.lane).unwrap_or_else(|| self.lane(&l.lane).map(|x| x.risk.lock().unwrap().size()).unwrap_or(0.0));
            let normal = self.normal_max_open(&l.lane);
            let shared_with: Vec<String> = groups.iter().find(|g| g.iter().any(|x| *x == l.lane)).map(|g| g.iter().filter(|x| **x != l.lane).map(|x| name_of(x)).collect()).unwrap_or_default();
            let by_mode: Vec<ModeWeight> = self.alloc.lock().unwrap().rows.get(&l.lane).map(|r| r.iter().filter(|w| w.mode != ALL).map(|w| ModeWeight { mode: w.mode.clone(), weight: w.weight, status: w.status.clone(), reason: w.reason.clone(), trades: w.trades }).collect()).unwrap_or_default();
            // the reason shown is the current mode's when that mode has its own verdict, else the lane's overall one
            let shown = if now_row.status == "exploring" && all_row.status != "exploring" { &all_row } else { &now_row };
            rows.push(AllocRow {
                lane: l.lane.clone(),
                name: l.name.clone(),
                weight,
                size_sol: if cfg.enabled { sized(lane_size, weight, self.alloc_min_viable()) } else { lane_size },
                max_open: if cfg.enabled { open_limit(normal, weight, self.alloc_exploring(&l.lane)) as u32 } else { normal as u32 },
                status: if !l.on { "off".into() } else { shown.status.clone() },
                reason: if !l.on { "Switched off".into() } else if !l.paused.is_empty() { "Paused: losing".into() } else { shown.reason.clone() },
                trades: all_row.trades,
                ci_low_pct: all_row.ci_low_pct,
                ci_high_pct: all_row.ci_high_pct,
                by_mode,
                shared_with,
            });
            if l.on {
                cands.push((l.lane.clone(), l.name.clone(), l.board.clone(), weight));
            }
        }
        rows.sort_by(|a, b| b.weight.partial_cmp(&a.weight).unwrap_or(std::cmp::Ordering::Equal).then(b.ci_low_pct.partial_cmp(&a.ci_low_pct).unwrap_or(std::cmp::Ordering::Equal)).then(a.name.cmp(&b.name)));
        AllocView { enabled: cfg.enabled, floor_pct: cfg.exploration_floor_pct, min_trades: cfg.min_trades, half_life_trades: cfg.half_life_trades, mode: mode.to_string(), champion: pick_champion(&cands, cfg.min_trades), rows }
    }

    // ------------------------------------------------------------ the weekly note

    /// The text of the "Strategy league" note: standings, weights per mode, groups and weight changes since the last note.
    pub fn league_text(&self, view: &AllocView, changes: &[(i64, String)]) -> String {
        let mut s = String::from("Weekly standings of the paper lanes by the lower end of the 95% range of the mean return per trade, with the weight the allocator gives each lane now (share of its normal paper size and open positions). Paper only.\n\n");
        match &view.champion {
            Some(c) => s.push_str(&format!("Best strategy right now: {} ({}). {} trades, {:.0}% won, net {:+.4} SOL, 95% range {} to {} per trade.\n\n", c.name, if c.proven { "proven" } else { "leading so far" }, c.trades, c.win_rate_pct, c.net_pnl_sol, c.ci_low_pct.map(|x| format!("{x:+.1}%")).unwrap_or("n/a".into()), c.ci_high_pct.map(|x| format!("{x:+.1}%")).unwrap_or("n/a".into()))),
            None => s.push_str("Best strategy right now: none yet, no lane has enough trades.\n\n"),
        }
        s.push_str("| Lane | Trades | 95% range of the mean | Weight now | Hot | Normal | Cold | Why |\n|---|---|---|---|---|---|---|---|\n");
        let mut rows = view.rows.clone();
        rows.sort_by(|a, b| b.ci_low_pct.partial_cmp(&a.ci_low_pct).unwrap_or(std::cmp::Ordering::Equal).then(a.name.cmp(&b.name)));
        for r in &rows {
            let ci = match (r.ci_low_pct, r.ci_high_pct) {
                (Some(a), Some(b)) => format!("{a:+.1}% to {b:+.1}%"),
                _ => "n/a".into(),
            };
            let m = |name: &str| r.by_mode.iter().find(|x| x.mode == name).map(|x| format!("{:.0}% ({})", x.weight * 100.0, x.status)).unwrap_or_else(|| "n/a".into());
            s.push_str(&format!("| {} | {} | {ci} | {:.0}% | {} | {} | {} | {} |\n", r.name, r.trades, r.weight * 100.0, m("hot"), m("normal"), m("cold"), r.reason));
        }
        let groups: Vec<String> = rows.iter().filter(|r| !r.shared_with.is_empty()).map(|r| format!("{} with {}", r.name, r.shared_with.join(", "))).collect();
        s.push_str("\n## Lanes that share an allocation\n\n");
        if groups.is_empty() {
            s.push_str("None. No two lanes keep buying the same coins.\n");
        }
        for g in groups {
            s.push_str(&format!("- {g}\n"));
        }
        s.push_str("\n## Weight changes this week\n\n");
        if changes.is_empty() {
            s.push_str("No lane changed status or moved its weight by a quarter or more.\n");
        }
        for (ts, t) in changes {
            s.push_str(&format!("- {} {t}\n", crate::timefmt::date_local(*ts)));
        }
        s
    }

    /// Once a week (or when `force`): write the "Strategy league" note and refresh Memory.md. Returns true when it wrote.
    pub fn alloc_weekly(&self, view: &AllocView, now: i64, force: bool) -> bool {
        let last = self.db.kv_get("alloc.note_ts").and_then(|v| v.parse::<i64>().ok());
        match last {
            None if !force => {
                // the first week starts now
                self.db.kv_set("alloc.note_ts", &now.to_string());
                return false;
            }
            Some(t) if !force && now - t < 7 * 86_400_000 => return false,
            _ => {}
        }
        let changes: Vec<(i64, String)> = self.alloc.lock().unwrap().changes.clone();
        let text = self.league_text(view, &changes);
        self.db.kv_set("alloc.note_ts", &now.to_string());
        self.db.kv_set("alloc.last_league", &text);
        self.alloc.lock().unwrap().changes.clear();
        self.db.kv_set("alloc.changes", "[]");
        self.alloc_save();
        crate::vault::on_strategy_league(&self.db, now, &text);
        crate::vault::write_memory(&self.db, now);
        self.hub.log("ALLOCATOR weekly Strategy league note written".to_string());
        true
    }
}

// ------------------------------------------------------------------ tests

#[cfg(test)]
mod tests {
    use super::*;

    fn pts(rets: &[f64]) -> Vec<Point> {
        rets.iter().enumerate().map(|(i, r)| Point { ts: 1_000 + i as i64, pnl_sol: r * 0.1, ret: *r }).collect()
    }

    fn cfg() -> AllocatorCfg {
        AllocatorCfg::default()
    }

    fn weigh_mode(mode: &str, p: &[Point], prior_mean: f64, prior_trades: u32, now: i64, paused: Option<&str>) -> Weight {
        let c = cfg();
        weigh(&Input { mode, points: p, coins: &[], prior_mean, prior_trades, cfg: &c, resamples: 3000, now, paused, seed: seed_of("lane", mode, p) })
    }

    fn winners(n: usize) -> Vec<f64> {
        (0..n).map(|i| if i % 5 == 0 { -0.01 } else { 0.03 }).collect()
    }

    fn losers(n: usize) -> Vec<f64> {
        (0..n).map(|i| if i % 5 == 0 { 0.01 } else { -0.03 }).collect()
    }

    #[test]
    fn thompson_sampling_is_seeded_and_deterministic() {
        let r = [0.02, -0.01, 0.03, 0.0, 0.04];
        assert_eq!(thompson_draw(&r, 0.0, 42), thompson_draw(&r, 0.0, 42));
        assert_ne!(thompson_draw(&r, 0.0, 42), thompson_draw(&r, 0.0, 43));
        assert_eq!(normal_draw(7), normal_draw(7));
        // the draws center on the posterior mean: the average of many seeds is close to it
        let (m, sd) = posterior(&r, 0.0);
        let avg: f64 = (0..4000u64).map(|s| thompson_draw(&r, 0.0, s)).sum::<f64>() / 4000.0;
        assert!((avg - m).abs() < sd * 0.1, "{avg} vs {m} (sd {sd})");
        // more trades narrow the spread
        let many: Vec<f64> = (0..200).map(|i| if i % 2 == 0 { 0.02 } else { 0.01 }).collect();
        assert!(posterior(&many, 0.0).1 < sd);
        // the mean moves toward the data
        assert!(posterior(&many, 0.0).0 > 0.012 && posterior(&many, 0.0).0 < 0.015);
        // a weight is always between the floor and 1
        for s in 0..200u64 {
            let w = draw_to_weight(thompson_draw(&r, 0.0, s), 0.05);
            assert!((0.05..=1.0).contains(&w));
        }
    }

    #[test]
    fn a_new_lane_starts_at_the_exploration_floor_and_keeps_it_until_enough_trades() {
        let w = weigh_mode(ALL, &[], 0.0, 0, 5_000, None);
        assert_eq!((w.status.as_str(), w.weight), ("exploring", 0.05));
        assert_eq!(w.reason, "Exploring: 0 of 30 trades");
        let p = pts(&winners(3));
        let w = weigh_mode(ALL, &p, 0.0, 0, 5_000, None);
        assert_eq!(w.weight, 0.05, "under 5 trades with no history: exactly the floor");
        // the floor is a minimum for an exploring lane at any trade count, however badly it samples
        for n in 5..30 {
            let w = weigh_mode(ALL, &pts(&losers(n)), 0.0, 0, 5_000, None);
            assert!(w.weight >= 0.05 && w.status == "exploring", "{n}: {w:?}");
            assert_eq!(w.reason, format!("Exploring: {n} of 30 trades"));
        }
        // a bigger floor in the settings is respected
        let mut c = cfg();
        c.exploration_floor_pct = 20.0;
        let w = weigh(&Input { mode: ALL, points: &[], coins: &[], prior_mean: 0.0, prior_trades: 0, cfg: &c, resamples: 100, now: 0, paused: None, seed: 1 });
        assert_eq!(w.weight, 0.2);
    }

    #[test]
    fn a_clear_winner_gets_the_full_size_and_a_clear_loser_the_floor() {
        let w = weigh_mode(ALL, &pts(&winners(40)), 0.0, 0, 9_999, None);
        assert_eq!((w.status.as_str(), w.weight), ("winning", 1.0));
        assert!(w.ci_low_pct.unwrap() > 0.0 && w.reason.starts_with("Winning: CI above 0"), "{}", w.reason);
        let l = weigh_mode(ALL, &pts(&losers(40)), 0.0, 0, 9_999, None);
        assert_eq!((l.status.as_str(), l.weight), ("losing", 0.05));
        assert!(l.ci_high_pct.unwrap() < 0.0);
        // a lane the existing auto-pause stopped is off everywhere
        let p = weigh_mode(ALL, &pts(&losers(40)), 0.0, 0, 9_999, Some("Paused after 40 trades: the mean return is -2%"));
        assert_eq!((p.status.as_str(), p.weight), ("paused", 0.0));
        assert!(p.reason.starts_with("Paused: losing"));
        // noisy but positive: unclear, sampled between the floor and 1
        let noisy: Vec<f64> = (0..30).map(|i| if i % 2 == 0 { 0.10 } else { -0.09 }).collect();
        let u = weigh_mode(ALL, &pts(&noisy), 0.0, 0, 9_999, None);
        assert_eq!(u.status, "unclear");
        assert!((0.05..=1.0).contains(&u.weight));
        assert_eq!(u.reason, "Unclear: CI includes 0, sized by sampling");
    }

    #[test]
    fn weights_are_kept_per_market_mode_so_a_lane_can_win_in_one_and_be_paused_in_another() {
        let now = 1_000 + 40;
        let hot = weigh_mode("hot", &pts(&winners(40)), 0.01, 80, now, None);
        let cold = weigh_mode("cold", &pts(&losers(40)), 0.01, 80, now, None);
        assert_eq!((hot.status.as_str(), hot.weight), ("winning", 1.0));
        assert_eq!((cold.status.as_str(), cold.weight), ("paused", 0.0));
        assert!(cold.reason.contains("in cold mode"), "{}", cold.reason);
        // a day later the paused mode gets one probe trade at the floor
        let probe = weigh_mode("cold", &pts(&losers(40)), 0.01, 80, now + RETEST_MS + 1, None);
        assert_eq!((probe.status.as_str(), probe.weight), ("probing", 0.05));
        // a mode with few trades leans on the lane's overall record: an overall winner is not cut to the floor in a new mode
        let fresh = weigh_mode("normal", &pts(&[0.04, 0.05, 0.03, 0.04, 0.05, 0.04]), 0.04, 100, now, None);
        assert_eq!(fresh.status, "exploring");
        assert!(fresh.weight > 0.5, "{fresh:?}");
        assert!(fresh.reason.contains("in normal mode"));
    }

    #[test]
    fn size_never_goes_above_the_configured_size_and_scales_with_the_weight() {
        for base in [0.05, 0.1, 0.25] {
            for w in [0.0, 0.05, 0.3, 0.5, 1.0, 1.7] {
                let s = sized(base, w, 0.053);
                assert!(s <= base + 1e-12, "{base} {w} -> {s}");
                if w > 0.0 {
                    assert!(s >= 0.053f64.min(base) - 1e-12, "{base} {w} -> {s}");
                } else {
                    assert_eq!(s, 0.0);
                }
            }
        }
        assert_eq!(sized(0.25, 1.0, 0.053), 0.25);
        assert!((sized(0.25, 0.5, 0.053) - 0.125).abs() < 1e-12);
        assert!((sized(0.25, 0.05, 0.053) - 0.053).abs() < 1e-12, "the floor never goes below the smallest size that passes the fee gate");
        assert!((sized(0.1, 0.05, 0.2) - 0.1).abs() < 1e-12, "and never above the configured size");
        assert_eq!(min_viable_size(0.0005), 0.053);
    }

    #[test]
    fn the_weight_also_limits_open_positions() {
        assert_eq!(open_limit(4, 1.0, false), 4);
        assert_eq!(open_limit(4, 0.5, false), 2);
        assert_eq!(open_limit(4, 0.05, false), 1, "a lane that trades keeps one slot");
        assert_eq!(open_limit(4, 0.05, true), 2, "an exploring lane keeps half its slots");
        assert_eq!(open_limit(4, 0.0, false), 0, "a paused lane has none");
        assert_eq!(open_limit(1, 0.05, true), 1);
        assert_eq!(open_limit(3, 9.0, false), 3, "never more than the normal limit");
    }

    #[test]
    fn lanes_that_buy_the_same_coins_share_one_allocation() {
        let coins = |lane: &str, ids: std::ops::Range<u32>| ids.map(|i| (lane.to_string(), format!("coin{i}"))).collect::<Vec<_>>();
        let mut e = coins("a", 0..20);
        e.extend(coins("b", 2..22)); // 18 of 20 shared
        e.extend(coins("c", 100..120)); // its own coins
        e.extend(coins("d", 0..5)); // too few coins to judge
        let g = corr_groups(&e);
        assert_eq!(g, vec![vec!["a".to_string(), "b".to_string()]]);
        // equal weights split the allocation; one coin cannot get double exposure
        let mut w = BTreeMap::new();
        w.insert("a".to_string(), 1.0);
        w.insert("b".to_string(), 1.0);
        w.insert("c".to_string(), 1.0);
        assert!((shared_weight("a", &w, &g, 0.05) - 0.5).abs() < 1e-12);
        assert!((shared_weight("b", &w, &g, 0.05) - 0.5).abs() < 1e-12);
        assert_eq!(shared_weight("c", &w, &g, 0.05), 1.0, "a lane with its own coins keeps its weight");
        // a winner next to a floor lane keeps nearly all of it; the other never drops under the floor
        w.insert("b".to_string(), 0.05);
        assert!(shared_weight("a", &w, &g, 0.05) > 0.94);
        assert!(shared_weight("b", &w, &g, 0.05) >= 0.047 && shared_weight("b", &w, &g, 0.05) <= 0.05);
        // a paused lane stays paused
        w.insert("b".to_string(), 0.0);
        assert_eq!(shared_weight("b", &w, &g, 0.05), 0.0);
        assert_eq!(shared_weight("a", &w, &g, 0.05), 1.0);
        // transitive overlap makes one group
        let mut t = coins("x", 0..20);
        t.extend(coins("y", 8..28));
        t.extend(coins("z", 16..36));
        assert_eq!(corr_groups(&t), vec![vec!["x".to_string(), "y".to_string(), "z".to_string()]], "x-y and y-z overlap 60%, so all three are one group");
    }

    #[test]
    fn the_champion_is_the_lane_with_the_highest_lower_end_of_the_range() {
        let b = |n: usize, rets: Vec<f64>| leaderboard::board(&pts(&rets[..n.min(rets.len())]), 30, 2000);
        let cands = vec![
            ("a".to_string(), "Lane A".to_string(), b(40, winners(40)), 1.0),
            ("b".to_string(), "Lane B".to_string(), b(40, (0..40).map(|_| 0.05).collect()), 1.0),
            ("c".to_string(), "Lane C".to_string(), b(40, losers(40)), 0.05),
            ("d".to_string(), "Lane D".to_string(), b(8, vec![0.5; 8]), 0.05),
        ];
        let c = pick_champion(&cands, 30).unwrap();
        assert_eq!((c.lane.as_str(), c.proven), ("b", true));
        assert!(c.text.contains("after 40 trades"));
        // nobody has 30 trades: the best with 10 or more is shown as unproven
        let few = vec![("a".to_string(), "Lane A".to_string(), b(12, winners(12)), 0.05), ("d".to_string(), "Lane D".to_string(), b(8, vec![0.5; 8]), 0.05)];
        let c = pick_champion(&few, 30).unwrap();
        assert_eq!((c.lane.as_str(), c.proven), ("a", false));
        assert!(c.text.starts_with("Leading so far, not proven"));
        assert!(pick_champion(&few[1..], 30).is_none());
    }

    #[test]
    fn a_weight_change_is_worded_plainly() {
        let w = |status: &str, weight: f64| Weight { mode: ALL.into(), weight, status: status.into(), reason: "r".into(), trades: 1, mean_ret_pct: 0.0, ci_low_pct: None, ci_high_pct: None, last_ts: 0, p: None, ahead: false, sampled: 0.0 };
        assert!(change_text("a", &w("exploring", 0.05), &w("winning", 1.0)).unwrap().contains("exploring to winning"));
        assert!(change_text("a", &w("unclear", 0.3), &w("unclear", 0.5)).is_none());
        assert!(change_text("a", &w("unclear", 0.3), &w("unclear", 0.7)).unwrap().contains("30% to 70%"));
    }

    #[test]
    fn the_daily_goal_nudge_is_bounded_and_zero_when_the_goal_is_met() {
        assert_eq!(target_gap(30, 30), 0.0);
        assert_eq!(target_gap(45, 30), 0.0);
        assert_eq!(target_gap(0, 30), 1.0);
        assert!((target_gap(15, 30) - 0.5).abs() < 1e-12);
        assert_eq!(target_gap(5, 0), 0.0, "no goal, no nudge");
        assert_eq!(catch_up_floor(0.05, 0.0), 0.05);
        assert!((catch_up_floor(0.05, 1.0) - 0.20).abs() < 1e-12);
        assert!((catch_up_floor(0.05, 0.5) - 0.125).abs() < 1e-12);
        assert_eq!(catch_up_floor(0.10, 1.0), 0.25, "never above 25%");
        assert_eq!(catch_up_floor(0.40, 1.0), 0.40, "a bigger shipped floor is kept");
        assert_eq!(catch_up_floor(0.05, f64::NAN), 0.05);
        assert_eq!(catch_up_floor(0.05, 9.0), 0.20);
    }

    #[test]
    fn a_lane_that_only_looks_good_among_many_is_not_called_winning() {
        let w = |p: f64, ahead: bool| Weight { mode: ALL.into(), weight: if ahead { 1.0 } else { 0.3 }, status: if ahead { "winning" } else { "unclear" }.into(), reason: String::new(), trades: 40, mean_ret_pct: 1.0, ci_low_pct: Some(0.1), ci_high_pct: Some(2.0), last_ts: 0, p: Some(p), ahead, sampled: 0.4 };
        let mut rows: BTreeMap<String, Vec<Weight>> = (0..30).map(|i| (format!("l{i}"), vec![w(0.6, false)])).collect();
        rows.insert("lucky".into(), vec![w(0.02, true)]);
        rows.insert("strong".into(), vec![w(0.00001, true)]);
        family_check(&mut rows);
        assert_eq!((rows["lucky"][0].status.as_str(), rows["lucky"][0].weight), ("unclear", 0.4));
        assert_eq!((rows["strong"][0].status.as_str(), rows["strong"][0].weight), ("winning", 1.0));
        // alone, the same lane passes: the check is about how many were looked at, and it can be undone
        rows.retain(|k, _| k == "lucky");
        family_check(&mut rows);
        assert_eq!(rows["lucky"][0].status, "winning");
    }

    #[test]
    fn many_winning_trades_on_a_handful_of_coins_are_not_a_winner() {
        let c = AllocatorCfg::default();
        let p: Vec<Point> = (0..40).map(|i| Point { ts: i, pnl_sol: 0.01, ret: 0.05 + (i % 7) as f64 * 0.005 }).collect();
        let names: Vec<String> = (0..40).map(|i| format!("m{}", i % 9)).collect();
        let coins: Vec<&str> = names.iter().map(|s| s.as_str()).collect();
        let w = weigh(&Input { mode: ALL, points: &p, coins: &coins, prior_mean: 0.0, prior_trades: 0, cfg: &c, resamples: 1000, now: 100, paused: None, seed: 1 });
        assert_eq!(w.p, None, "nine coins prove nothing");
        let mut rows = BTreeMap::from([("l".to_string(), vec![w])]);
        family_check(&mut rows);
        assert_eq!(rows["l"][0].status, "unclear");
        // paused lanes keep their p value, so they still count among the things looked at
        let w = weigh(&Input { mode: ALL, points: &p, coins: &[], prior_mean: 0.0, prior_trades: 0, cfg: &c, resamples: 1000, now: 100, paused: Some("x: y"), seed: 1 });
        assert!(w.status == "paused" && w.p.is_some());
    }

    /// A lane whose mean return per trade is `before` for the first `split` trades and `after` from then on, with memecoin sized noise.
    fn series(n: usize, split: usize, before: f64, after: f64, seed: u64) -> Vec<Point> {
        (0..n).map(|i| {
            let r = if i < split { before } else { after } + 0.12 * normal_draw(seed.wrapping_mul(7919) ^ i as u64);
            Point { ts: i as i64, pnl_sol: r * 0.1, ret: r }
        }).collect()
    }

    /// (old, discounted): weight x return summed over several replayed lanes of one shape.
    fn replayed(before: f64, after: f64) -> (f64, f64) {
        let c = AllocatorCfg::default();
        let d = AllocatorCfg { half_life_trades: 150, ..c.clone() };
        (0..6u64).fold((0.0, 0.0), |a, seed| {
            let p = series(500, 250, before, after, seed + 1);
            (a.0 + replay(&p, &c, seed).0, a.1 + replay(&p, &d, seed).0)
        })
    }

    #[test]
    fn forgetting_reacts_sooner_when_a_lane_stops_working() {
        let (old, new) = replayed(0.04, -0.04);
        println!("turns bad: keep all {old:.3}, forget {new:.3}");
        assert!(new > old, "{new} {old}");
        let (old, new) = replayed(0.04, 0.04);
        println!("steady good: keep all {old:.3}, forget {new:.3}");
        assert!(new > 0.9 * old, "not much worse on a steady lane: {new} {old}");
        let (old, new) = replayed(-0.04, -0.04);
        println!("steady bad: keep all {old:.3}, forget {new:.3}");
        assert!(new > old - 0.1 * old.abs(), "{new} {old}");
        // off by default: the replay here is on made up trades, so it only shows the mechanics work
        assert_eq!(AllocatorCfg::default().half_life_trades, 0);
    }

    /// Run on a real database before switching forgetting on:
    /// `CT_REPLAY_DB=path/to/claude-trader.db cargo test -p claude-trader-engine replay_stored_trades -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn replay_stored_trades() {
        let path = std::env::var("CT_REPLAY_DB").expect("set CT_REPLAY_DB to a copy of the app's database");
        let conn = rusqlite::Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        let mut st = conn.prepare("SELECT lane,ts,pnl_sol,ret FROM alloc_trades ORDER BY lane,ts,pos_id").unwrap();
        let mut lanes: BTreeMap<String, Vec<Point>> = BTreeMap::new();
        for r in st.query_map([], |r| Ok((r.get::<_, String>(0)?, Point { ts: r.get(1)?, pnl_sol: r.get(2)?, ret: r.get(3)? }))).unwrap().flatten() {
            lanes.entry(r.0).or_default().push(r.1);
        }
        let c = AllocatorCfg::default();
        for half in [100, 150, 200] {
            let d = AllocatorCfg { half_life_trades: half, ..c.clone() };
            let (mut old, mut new) = (0.0, 0.0);
            for (lane, p) in &lanes {
                let seed = seed_of(lane, ALL, p);
                old += replay(p, &c, seed).0;
                new += replay(p, &d, seed).0;
            }
            println!("half life {half}: keep all {old:.4}, forget {new:.4} (sum of weight x return over {} lanes)", lanes.len());
        }
    }
}
