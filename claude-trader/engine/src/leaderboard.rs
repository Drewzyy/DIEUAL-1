//! Leaderboard math for the Strategy Lab and the live paper lanes (SPEC 6d): the same numbers for both, from a list of closed
//! trades. Net P/L is always after every fee (the trades already carry it). The verdict uses the 95% bootstrap range of the mean
//! return per trade (`stats.rs`), not the win rate, so a lucky streak does not read as "promising".

use serde::{Deserialize, Serialize};

/// One closed trade: when it closed, its net P/L in SOL and its return (P/L divided by the trade size, 0.02 = +2%).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point {
    pub ts: i64,
    pub pnl_sol: f64,
    pub ret: f64,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Verdict {
    /// The lower end of the 95% range of the mean return is above 0.
    Promising,
    /// The mean return is not above 0 (or the whole range is below 0).
    Losing,
    /// The mean is above 0 but the range still includes 0: it could be luck.
    Unclear,
    NotEnough,
}

impl Verdict {
    pub fn text(self) -> &'static str {
        match self {
            Verdict::Promising => "Promising (CI above 0)",
            Verdict::Losing => "Losing",
            Verdict::Unclear => "Unclear (CI includes 0)",
            Verdict::NotEnough => "Not enough trades",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Board {
    pub trades: u32,
    pub wins: u32,
    pub win_rate_pct: f64,
    pub net_pnl_sol: f64,
    pub avg_pnl_sol: f64,
    pub mean_ret_pct: f64,
    pub ci_low_pct: Option<f64>,
    pub ci_high_pct: Option<f64>,
    pub profit_factor: Option<f64>,
    /// Largest fall of the running total (SOL), a positive number.
    pub max_drawdown_sol: f64,
    pub verdict: Verdict,
    pub verdict_text: String,
}

impl Default for Board {
    fn default() -> Self {
        board(&[], 30, 2000)
    }
}

/// Largest peak-to-trough fall of the running P/L, in the order given (a positive number, 0 when it never falls).
pub fn max_drawdown(pnls: &[f64]) -> f64 {
    let (mut run, mut peak, mut dd) = (0.0f64, 0.0f64, 0.0f64);
    for p in pnls {
        run += p;
        peak = peak.max(run);
        dd = dd.max(peak - run);
    }
    dd
}

fn seed_of(points: &[Point]) -> u64 {
    0xB7E5u64 ^ (points.len() as u64).wrapping_mul(0x9E37_79B9) ^ ((points.iter().map(|p| p.ret).sum::<f64>() * 1e9) as i64 as u64)
}

pub fn verdict_of(n: u32, min_trades: u32, mean: f64, ci: Option<(f64, f64)>) -> Verdict {
    if n < min_trades {
        return Verdict::NotEnough;
    }
    match ci {
        None => Verdict::NotEnough,
        Some((lo, hi)) => {
            if lo > 0.0 {
                Verdict::Promising
            } else if mean <= 0.0 || hi < 0.0 {
                Verdict::Losing
            } else {
                Verdict::Unclear
            }
        }
    }
}

/// The leaderboard row of a list of trades. Trades are put in closing order first (the drawdown depends on it).
pub fn board(points: &[Point], min_trades: u32, resamples: u32) -> Board {
    let mut v: Vec<Point> = points.to_vec();
    v.sort_by_key(|p| p.ts);
    let n = v.len() as u32;
    let rets: Vec<f64> = v.iter().map(|p| p.ret).collect();
    let pnls: Vec<f64> = v.iter().map(|p| p.pnl_sol).collect();
    let wins = pnls.iter().filter(|p| **p > 0.0).count() as u32;
    let gain: f64 = pnls.iter().filter(|p| **p > 0.0).sum();
    let loss: f64 = -pnls.iter().filter(|p| **p < 0.0).sum::<f64>();
    let total: f64 = pnls.iter().sum();
    let mean = crate::stats::mean(&rets);
    let ci = crate::stats::bootstrap_mean_ci(&rets, resamples, seed_of(&v));
    let verdict = verdict_of(n, min_trades, mean, ci.map(|c| (c.1, c.2)));
    Board {
        trades: n,
        wins,
        win_rate_pct: if n == 0 { 0.0 } else { wins as f64 / n as f64 * 100.0 },
        net_pnl_sol: total,
        avg_pnl_sol: if n == 0 { 0.0 } else { total / n as f64 },
        mean_ret_pct: mean * 100.0,
        ci_low_pct: ci.map(|c| c.1 * 100.0),
        ci_high_pct: ci.map(|c| c.2 * 100.0),
        profit_factor: if loss > 0.0 { Some(gain / loss) } else { None },
        max_drawdown_sol: max_drawdown(&pnls),
        verdict,
        verdict_text: verdict.text().into(),
    }
}

/// A lane beside the random-entry control over the hours in which both closed trades.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct VsControl {
    /// The lane's mean return per trade minus the control's, in percentage points.
    pub diff_pct: f64,
    pub lane_trades: u32,
    pub control_trades: u32,
}

/// Fewest trades on each side, in the shared hours, before a difference is shown.
pub const VS_MIN_TRADES: usize = 10;

pub fn vs_control(lane: &[Point], control: &[Point]) -> Option<VsControl> {
    let hours = |p: &[Point]| p.iter().map(|x| x.ts.div_euclid(3_600_000)).collect::<std::collections::HashSet<i64>>();
    let (a, b) = (hours(lane), hours(control));
    let rets = |p: &[Point], other: &std::collections::HashSet<i64>| p.iter().filter(|x| other.contains(&x.ts.div_euclid(3_600_000))).map(|x| x.ret).collect::<Vec<f64>>();
    let (l, c) = (rets(lane, &b), rets(control, &a));
    if l.len() < VS_MIN_TRADES || c.len() < VS_MIN_TRADES {
        return None;
    }
    Some(VsControl { diff_pct: (crate::stats::mean(&l) - crate::stats::mean(&c)) * 100.0, lane_trades: l.len() as u32, control_trades: c.len() as u32 })
}

/// Auto-pause rule for a live paper lane: at least `min_trades` closed trades and the UPPER end of the 95% bootstrap range of the
/// mean return is below 0. Returns the plain note to store with the pause. A lane that merely loses on average, with a range that still
/// reaches above 0, is not paused: that could be bad luck.
pub fn pause_reason(points: &[Point], min_trades: u32, resamples: u32) -> Option<String> {
    if (points.len() as u32) < min_trades {
        return None;
    }
    let rets: Vec<f64> = points.iter().map(|p| p.ret).collect();
    let mut sorted = points.to_vec();
    sorted.sort_by_key(|p| p.ts);
    let (m, lo, hi) = crate::stats::bootstrap_mean_ci(&rets, resamples, seed_of(&sorted))?;
    if hi < 0.0 {
        Some(format!("Paused after {} trades: the mean return is {:+.2}% per trade and the 95% range is {:+.2}% to {:+.2}%, entirely below 0. New entries are off; open trades finish normally.", points.len(), m * 100.0, lo * 100.0, hi * 100.0))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pts(rets: &[f64]) -> Vec<Point> {
        rets.iter().enumerate().map(|(i, r)| Point { ts: i as i64, pnl_sol: r * 0.1, ret: *r }).collect()
    }

    #[test]
    fn the_row_has_trades_win_rate_net_average_profit_factor_and_drawdown() {
        // +10, -5, +10, -20, +5 (percent of a 0.1 SOL trade)
        let b = board(&pts(&[0.10, -0.05, 0.10, -0.20, 0.05]), 3, 2000);
        assert_eq!((b.trades, b.wins), (5, 3));
        assert!((b.win_rate_pct - 60.0).abs() < 1e-9);
        assert!((b.net_pnl_sol - 0.0).abs() < 1e-12, "{}", b.net_pnl_sol);
        assert!((b.avg_pnl_sol - 0.0).abs() < 1e-12);
        // gains 0.025 SOL, losses 0.025 SOL
        assert!((b.profit_factor.unwrap() - 1.0).abs() < 1e-9);
        // running: +0.01, +0.005, +0.015, -0.005, 0: peak 0.015, trough -0.005 => 0.02
        assert!((b.max_drawdown_sol - 0.02).abs() < 1e-12, "{}", b.max_drawdown_sol);
        assert!((b.mean_ret_pct - 0.0).abs() < 1e-9);
        assert!(b.ci_low_pct.unwrap() <= b.mean_ret_pct && b.mean_ret_pct <= b.ci_high_pct.unwrap());
    }

    #[test]
    fn the_drawdown_is_the_largest_fall_not_the_last_one_and_zero_when_it_never_falls() {
        assert!((max_drawdown(&[1.0, -2.0, 0.5, -0.5, 4.0, -1.0]) - 2.0).abs() < 1e-12);
        assert_eq!(max_drawdown(&[1.0, 1.0, 1.0]), 0.0);
        assert!((max_drawdown(&[-1.0, -1.0]) - 2.0).abs() < 1e-12, "a lane that only loses falls from the start");
        assert_eq!(max_drawdown(&[]), 0.0);
        // order matters: the board sorts by closing time first
        let mut shuffled = pts(&[0.1, 0.1, -0.3, 0.1]);
        shuffled.reverse();
        shuffled.iter_mut().enumerate().for_each(|(i, p)| p.ts = 100 - i as i64);
        assert!((board(&shuffled, 3, 500).max_drawdown_sol - max_drawdown(&[0.01, 0.01, -0.03, 0.01])).abs() < 1e-12);
    }

    #[test]
    fn the_bootstrap_range_is_repeatable_and_drives_the_verdict() {
        let good: Vec<f64> = (0..40).map(|i| if i % 5 == 0 { -0.01 } else { 0.03 }).collect();
        let a = board(&pts(&good), 30, 4000);
        let b = board(&pts(&good), 30, 4000);
        assert_eq!(a, b, "the same trades always give the same range");
        assert_eq!(a.verdict, Verdict::Promising);
        assert_eq!(a.verdict_text, "Promising (CI above 0)");
        assert!(a.ci_low_pct.unwrap() > 0.0);
        // clearly losing
        let bad: Vec<f64> = (0..40).map(|i| if i % 5 == 0 { 0.01 } else { -0.03 }).collect();
        let l = board(&pts(&bad), 30, 4000);
        assert_eq!((l.verdict, l.verdict_text.as_str()), (Verdict::Losing, "Losing"));
        assert!(l.ci_high_pct.unwrap() < 0.0);
        // a positive mean with a range that includes 0 is not promising
        let noisy: Vec<f64> = (0..30).map(|i| if i % 2 == 0 { 0.10 } else { -0.09 }).collect();
        let u = board(&pts(&noisy), 30, 4000);
        assert!(u.mean_ret_pct > 0.0);
        assert_eq!(u.verdict, Verdict::Unclear);
        // too few trades, however good
        let few = board(&pts(&good[..20]), 30, 4000);
        assert_eq!((few.verdict, few.verdict_text.as_str()), (Verdict::NotEnough, "Not enough trades"));
        assert_eq!(board(&[], 30, 4000).verdict, Verdict::NotEnough);
    }

    #[test]
    fn the_bootstrap_matches_a_hand_checked_case() {
        // a constant return has a zero width range equal to the mean
        let b = board(&pts(&[0.02; 35]), 30, 1000);
        assert!((b.ci_low_pct.unwrap() - 2.0).abs() < 1e-9 && (b.ci_high_pct.unwrap() - 2.0).abs() < 1e-9);
        assert_eq!(b.profit_factor, None, "no losing trade: the factor is undefined, not infinite");
        // two values, mean 0: the 95% range of resampled means spans the two extremes' halves
        let two: Vec<f64> = (0..40).map(|i| if i % 2 == 0 { 0.1 } else { -0.1 }).collect();
        let t = board(&pts(&two), 30, 4000);
        assert!(t.mean_ret_pct.abs() < 1e-9);
        let (lo, hi) = (t.ci_low_pct.unwrap(), t.ci_high_pct.unwrap());
        // standard error of the mean is 0.1/sqrt(40) = 1.58%, so the 95% range is about +-3.1%
        assert!((lo + 3.1).abs() < 0.6 && (hi - 3.1).abs() < 0.6, "{lo} {hi}");
    }

    #[test]
    fn a_lane_is_compared_with_the_control_over_the_shared_hours_only() {
        let at = |hour: i64, n: usize, ret: f64| (0..n).map(move |i| Point { ts: hour * 3_600_000 + i as i64, pnl_sol: ret * 0.1, ret });
        // the lane made +10% in an hour the control also traded (+4%), and -50% in an hour it did not
        let lane: Vec<Point> = at(1, 12, 0.10).chain(at(5, 12, -0.50)).collect();
        let control: Vec<Point> = at(1, 12, 0.04).chain(at(9, 12, 0.90)).collect();
        let v = vs_control(&lane, &control).unwrap();
        assert_eq!((v.lane_trades, v.control_trades), (12, 12));
        assert!((v.diff_pct - 6.0).abs() < 1e-9, "{}", v.diff_pct);
        assert_eq!(vs_control(&lane, &control[..5]), None, "too few control trades");
        assert_eq!(vs_control(&lane, &[]), None);
    }

    #[test]
    fn auto_pause_needs_30_trades_and_the_whole_range_below_zero() {
        let bad: Vec<f64> = (0..40).map(|i| if i % 5 == 0 { 0.01 } else { -0.03 }).collect();
        let note = pause_reason(&pts(&bad), 30, 4000).expect("40 losing trades pause the lane");
        assert!(note.contains("40 trades") && note.contains("entirely below 0"), "{note}");
        assert!(pause_reason(&pts(&bad[..29]), 30, 4000).is_none(), "29 trades are not enough");
        assert!(pause_reason(&pts(&bad[..30]), 30, 4000).is_some(), "exactly 30 is");
        // a losing average whose range still reaches above 0 is bad luck until shown otherwise
        let noisy: Vec<f64> = (0..30).map(|i| if i % 2 == 0 { 0.08 } else { -0.09 }).collect();
        assert!(crate::stats::mean(&noisy) < 0.0);
        assert!(pause_reason(&pts(&noisy), 30, 4000).is_none());
        // a winning lane is never paused
        let good: Vec<f64> = (0..40).map(|_| 0.02).collect();
        assert!(pause_reason(&pts(&good), 30, 4000).is_none());
    }
}
