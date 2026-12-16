//! The gate for the pattern vote. The vote may change real (paper) trades only if, on days it was never fitted on, voting beat not
//! voting with a confidence range that stays above zero. Otherwise it stays in shadow: it is computed and shown, never applied.
//! Time ordered, no lookahead (every question goes through `Index::query`, which hides the asked day and a purge gap), and it uses
//! the same bootstrap range as the other learning checks. Re-run weekly.

use super::features::{dequant, out_pct, Row};
use super::matcher::{vote_of, Index, Vote, COST_PCT, HEAD, K, PURGE_DAYS};
use super::store::TradeRec;
use serde::Serialize;

pub const MIN_TEST_DAYS: u32 = 60;
pub const MIN_TRADES: usize = 30;
/// The slots asked about on each test day (about every hour).
pub const SLOTS: [u8; 6] = [5, 17, 29, 41, 53, 65];
pub const MAX_TEST_DAYS: usize = 500;

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Verdict {
    /// "active" or "shadow".
    pub status: String,
    pub reason: String,
    pub test_days: u32,
    /// Mean gain per test day, in percent of price, of voting over not voting.
    pub mean_gain: f64,
    pub ts: i64,
}

impl Verdict {
    pub fn shadow(reason: &str) -> Verdict {
        Verdict { status: "shadow".into(), reason: reason.into(), test_days: 0, mean_gain: 0.0, ts: 0 }
    }
    pub fn active(&self) -> bool {
        self.status == "active"
    }
}

/// One test day: the sum over its slots of (voted result minus unvoted result), in percent of price.
pub fn walk_forward(idx: &Index, rows: &[Row], test_from_day: i32, slots: &[u8]) -> Vec<(i32, f64)> {
    let mut days: Vec<i32> = rows.iter().filter(|r| r.day >= test_from_day).map(|r| r.day).collect();
    days.dedup();
    let skip = days.len().saturating_sub(MAX_TEST_DAYS);
    let days = &days[skip..];
    // skill is measured against the plain average outcome of the days before the test (a size cut looks good in any market where the
    // average long loses its cost, which is not skill)
    let prior: Vec<f64> = rows.iter().filter(|r| r.day < test_from_day).map(|r| (out_pct(r.f[HEAD]) - COST_PCT) as f64).collect();
    let mu = if prior.is_empty() { 0.0 } else { prior.iter().sum::<f64>() / prior.len() as f64 };
    let mut out = vec![];
    for d in days {
        let mut gain = 0.0f64;
        let mut any = false;
        for r in rows.iter().filter(|r| r.day == *d && slots.contains(&r.slot)) {
            let x = dequant(&r.v);
            let Some(m) = idx.query(&x, r.slot, r.day, PURGE_DAYS, K) else { continue };
            let base = (out_pct(r.f[HEAD]) - COST_PCT) as f64 - mu;
            gain += vote_of(&m).size_mult() * base - base;
            any = true;
        }
        if any {
            out.push((*d, gain / slots.len() as f64));
        }
    }
    out
}

/// Turn the per day gains (and optionally real paper and replay trades with their recorded votes) into the verdict.
pub fn decide(gains: &[(i32, f64)], trades: &[TradeRec], now: i64) -> Verdict {
    let n = gains.len() as u32;
    let mean = if gains.is_empty() { 0.0 } else { gains.iter().map(|g| g.1).sum::<f64>() / gains.len() as f64 };
    let mut v = Verdict { status: "shadow".into(), reason: String::new(), test_days: n, mean_gain: mean, ts: now };
    if n < MIN_TEST_DAYS {
        v.reason = format!("Not enough test days yet: {n} of {MIN_TEST_DAYS}. The vote is shown but changes nothing.");
        return v;
    }
    let series: Vec<f64> = gains.iter().map(|g| g.1 / 100.0).collect();
    let (ok, text) = crate::stats::holdout_verdict(&series, MIN_TEST_DAYS, 2000);
    if !ok {
        v.reason = format!("Voting did not beat not voting on test days it never saw. {text} The vote is shown but changes nothing.");
        return v;
    }
    // time ordered thirds: each must be at least break even, so one lucky stretch does not carry it
    let third = gains.len() / 3;
    for k in 0..3 {
        let part = &gains[k * third..if k == 2 { gains.len() } else { (k + 1) * third }];
        let m = part.iter().map(|g| g.1).sum::<f64>() / part.len() as f64;
        if m < 0.0 {
            v.reason = format!("The gain was not steady: the {} third of the test period lost. The vote is shown but changes nothing.", ["first", "middle", "last"][k]);
            return v;
        }
    }
    // real paper and replay trades that carried a vote must not contradict it
    let voted: Vec<f64> = trades.iter().filter_map(|t| Vote::parse(&t.vote).map(|vt| (vt.size_mult() - 1.0) * t.ret)).collect();
    if voted.len() >= MIN_TRADES {
        let m = voted.iter().sum::<f64>() / voted.len() as f64;
        if m < 0.0 {
            v.reason = format!("The test days passed, but {} recorded trades say voting would have cost money ({:+.3}% per trade). The vote is shown but changes nothing.", voted.len(), m * 100.0);
            return v;
        }
    }
    v.status = "active".into();
    v.reason = format!("Voting beat not voting on {n} test days it never saw. {text}");
    v
}

pub fn run(idx: &Index, rows: &[Row], trades: &[TradeRec], now: i64) -> Verdict {
    let Some(last) = rows.last().map(|r| r.day) else { return Verdict::shadow("No scenarios stored yet.") };
    let first = rows.first().map(|r| r.day).unwrap_or(last);
    // the first third of the history is never a test day: it is only ever the memory
    let from = first + (last - first) / 3;
    decide(&walk_forward(idx, rows, from, &SLOTS), trades, now)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stocks::matcher::tests::fake_rows;
    use crate::stocks::matcher::MAX_ROWS;

    fn verdict_for(signal: bool, seed: u64) -> Verdict {
        let rows = fake_rows(400, signal, seed);
        let idx = Index::build(rows.clone(), MAX_ROWS);
        let slots: Vec<u8> = vec![3, 8, 13, 18];
        let from = 10_000 + 280;
        decide(&walk_forward(&idx, &rows, from, &slots), &[], 5)
    }

    #[test]
    fn a_planted_signal_goes_active() {
        let v = verdict_for(true, 3);
        assert!(v.active(), "{v:?}");
        assert!(v.mean_gain > 0.0 && v.test_days >= 60);
    }

    #[test]
    fn pure_noise_stays_in_shadow() {
        for seed in [1u64, 2, 3] {
            let v = verdict_for(false, seed);
            assert!(!v.active(), "seed {seed}: {v:?}");
        }
    }

    #[test]
    fn too_few_days_and_contradicting_trades_keep_it_in_shadow() {
        let few: Vec<(i32, f64)> = (0..10).map(|d| (d, 1.0)).collect();
        assert!(decide(&few, &[], 0).reason.contains("Not enough"));
        let good: Vec<(i32, f64)> = (0..120).map(|d| (d, if d % 5 == 0 { -0.01 } else { 0.05 })).collect();
        assert!(decide(&good, &[], 0).active());
        // thirty boosted trades that all lost say the vote hurts
        let t = |vote: &str, ret: f64| TradeRec { src: "replay".into(), day: 1, lane: "orb5".into(), symbol: "SPY".into(), entry_ms: 0, exit_ms: 0, entry_px: 1.0, exit_px: 1.0, shares: 1.0, fees: 0.0, pnl: ret, ret, reason: String::new(), vote: vote.into(), regime: String::new() };
        let bad: Vec<TradeRec> = (0..40).map(|_| t("boost", -0.01)).collect();
        let v = decide(&good, &bad, 0);
        assert!(!v.active() && v.reason.contains("recorded trades"), "{v:?}");
        // a steady gain that is all in the first third is not trusted
        let early: Vec<(i32, f64)> = (0..120).map(|d| (d, if d < 40 { 0.5 } else { -0.001 })).collect();
        assert!(!decide(&early, &[], 0).active());
        assert!(!Verdict::shadow("x").active());
    }
}
