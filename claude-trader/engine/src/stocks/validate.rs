//! The gate for the pattern vote. The vote may change real (paper) trades only if it would have helped the trades the lanes
//! actually took. The test set is the replay record: every replayed lane trade, net of fees, spread and slippage, with the vote it
//! was given at entry (replay records the vote but never applies it, so skipped trades are there too). Each day is replayed with a
//! memory that holds only earlier days, lanes do not compete for money or for room in a symbol, and a day replayed twice counts once.
//!
//! The gain of one trade is (vote size minus 1) times how much the trade beat its own lane's average on earlier days, so cutting a
//! losing lane is not counted as skill. Trades of all lanes and symbols become one number per day, weighted back to how common that
//! kind of day is, and the range comes from a block bootstrap (runs of days), because market moods cluster. Re-run weekly.

use super::matcher::Vote;
use super::store::{TradeRec, REPLAY_MODEL};
use serde::Serialize;
use std::collections::BTreeMap;

/// Raise when the test changes: a stored verdict from another version is thrown away.
pub const GATE_VERSION: u32 = 2;
pub const MIN_TEST_DAYS: u32 = 60;
/// Recorded trades needed before the live record may overrule the replay test.
pub const MIN_TRADES: usize = 30;
/// A lane needs this many trades on earlier days before its average means anything.
pub const MIN_PRIOR: u32 = 10;
/// Days in one block of the bootstrap.
pub const BLOCK_DAYS: usize = 5;
/// Test days after first switching on before those days alone may switch it off again.
pub const MIN_AFTER_DAYS: usize = 20;

#[derive(Debug, Clone, Serialize, serde::Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Verdict {
    /// "active" or "shadow".
    pub status: String,
    pub reason: String,
    pub test_days: u32,
    /// Mean gain per trade per test day, in percent of the money in the trade, of voting over not voting.
    pub mean_gain: f64,
    pub ts: i64,
    pub gate: u32,
    /// The kind of replay (`REPLAY_MODEL`) the test rows were made by.
    pub replay_model: i64,
}

impl Default for Verdict {
    fn default() -> Self {
        Verdict { status: "shadow".into(), reason: String::new(), test_days: 0, mean_gain: 0.0, ts: 0, gate: 0, replay_model: 0 }
    }
}

impl Verdict {
    pub fn shadow(reason: &str) -> Verdict {
        Verdict { reason: reason.into(), gate: GATE_VERSION, replay_model: REPLAY_MODEL, ..Default::default() }
    }
    pub fn active(&self) -> bool {
        self.status == "active" && self.current()
    }
    /// Made by this version of the test on this kind of replay.
    pub fn current(&self) -> bool {
        self.gate == GATE_VERSION && self.replay_model == REPLAY_MODEL
    }
}

/// One replayed day: the gain of voting and the result of the voted trades themselves, both per trade (fractions).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DayGain {
    pub day: i32,
    pub gain: f64,
    pub voted: f64,
}

/// Running (count, sum) of each lane's returns.
type LaneSums = BTreeMap<String, (u32, f64)>;

fn prior_mean(s: &LaneSums, lane: &str) -> Option<f64> {
    s.get(lane).filter(|(n, _)| *n >= MIN_PRIOR).map(|(n, sum)| sum / *n as f64)
}

/// The test days, oldest first. `natural` is the share of each kind of day among all stored days: replay picks weak and rare
/// kinds more often, so each day is weighted by natural share over replayed share. Empty means no weighting.
pub fn day_gains(replay: &[TradeRec], natural: &BTreeMap<String, f64>) -> Vec<DayGain> {
    let mut days: BTreeMap<i32, Vec<&TradeRec>> = BTreeMap::new();
    for t in replay {
        days.entry(t.day).or_default().push(t);
    }
    let mut lanes = LaneSums::new();
    let mut out: Vec<(DayGain, String)> = vec![];
    for (day, trades) in days {
        let (mut gain, mut voted, mut n) = (0.0, 0.0, 0u32);
        for t in &trades {
            let (Some(v), Some(mu)) = (Vote::parse(&t.vote), prior_mean(&lanes, &t.lane)) else { continue };
            gain += (v.size_mult() - 1.0) * (t.ret - mu);
            voted += v.size_mult() * t.ret;
            n += 1;
        }
        if n > 0 {
            out.push((DayGain { day, gain: gain / n as f64, voted: voted / n as f64 }, trades[0].regime.clone()));
        }
        // the day joins the average only after it was judged
        for t in &trades {
            let e = lanes.entry(t.lane.clone()).or_default();
            e.0 += 1;
            e.1 += t.ret;
        }
    }
    let mut share: BTreeMap<String, f64> = BTreeMap::new();
    for (_, r) in &out {
        *share.entry(r.clone()).or_default() += 1.0 / out.len() as f64;
    }
    out.into_iter()
        .map(|(mut g, r)| {
            let w = match (natural.get(&r), share.get(&r)) {
                (Some(n), Some(s)) if *s > 0.0 => n / s,
                _ => 1.0,
            };
            g.gain *= w;
            g.voted *= w;
            g
        })
        .collect()
}

fn mean(xs: impl Iterator<Item = f64>) -> f64 {
    let (n, s) = xs.fold((0u32, 0.0), |a, x| (a.0 + 1, a.1 + x));
    if n == 0 { 0.0 } else { s / n as f64 }
}

/// Turn the test days (and the real paper trades with their recorded votes) into the verdict. `since` is the last test day at the
/// time the vote was first switched on: the days after it must keep agreeing.
pub fn decide(gains: &[DayGain], replay: &[TradeRec], live: &[TradeRec], since: Option<i32>, now: i64) -> Verdict {
    let n = gains.len() as u32;
    let mut v = Verdict { test_days: n, mean_gain: mean(gains.iter().map(|g| g.gain)) * 100.0, ts: now, ..Verdict::shadow("") };
    let stay = "The vote is shown but changes nothing.";
    if n < MIN_TEST_DAYS {
        v.reason = format!("Not enough replayed days with votes yet: {n} of {MIN_TEST_DAYS}. {stay}");
        return v;
    }
    let series: Vec<f64> = gains.iter().map(|g| g.gain).collect();
    let Some((m, lo, hi)) = crate::stats::block_bootstrap_mean_ci(&series, BLOCK_DAYS, 2000, 0x6A7E) else {
        v.reason = format!("The test days could not be measured. {stay}");
        return v;
    };
    let range = format!("Gain per trade {:+.3}%, 95% range {:+.3}% to {:+.3}%.", m * 100.0, lo * 100.0, hi * 100.0);
    if !(m > 0.0 && lo > 0.0) {
        v.reason = format!("Voting did not clearly beat not voting on the lane trades of {n} replayed days. {range} {stay}");
        return v;
    }
    let book = mean(gains.iter().map(|g| g.voted));
    if book <= 0.0 {
        v.reason = format!("Voting lost less, but the trades it kept still lost money after costs ({:+.3}% per trade). {stay}", book * 100.0);
        return v;
    }
    // time ordered thirds: each must be at least break even, so one lucky stretch does not carry it
    let third = gains.len() / 3;
    for k in 0..3 {
        let part = &gains[k * third..if k == 2 { gains.len() } else { (k + 1) * third }];
        if mean(part.iter().map(|g| g.gain)) < 0.0 {
            v.reason = format!("The gain was not steady: the {} third of the test period lost. {stay}", ["first", "middle", "last"][k]);
            return v;
        }
    }
    if let Some(s) = since {
        let after: Vec<f64> = gains.iter().filter(|g| g.day > s).map(|g| g.gain).collect();
        if after.len() >= MIN_AFTER_DAYS && mean(after.iter().copied()) <= 0.0 {
            v.reason = format!("The gain did not hold on the {} test days after the vote was first switched on. {stay}", after.len());
            return v;
        }
    }
    // real paper trades that carried a vote must not contradict it (they are never added to the test itself)
    let mut lanes = LaneSums::new();
    for t in replay {
        let e = lanes.entry(t.lane.clone()).or_default();
        e.0 += 1;
        e.1 += t.ret;
    }
    let real: Vec<f64> = live.iter().filter_map(|t| Some((Vote::parse(&t.vote)?.size_mult() - 1.0) * (t.ret - prior_mean(&lanes, &t.lane)?))).collect();
    if real.len() >= MIN_TRADES {
        let m = mean(real.iter().copied());
        if m < 0.0 {
            v.reason = format!("The replayed days passed, but {} real paper trades say voting would have cost money ({:+.3}% per trade). {stay}", real.len(), m * 100.0);
            return v;
        }
    }
    v.status = "active".into();
    v.reason = format!("Voting beat not voting on the lane trades of {n} replayed days. {range}");
    v
}

pub fn run(replay: &[TradeRec], live: &[TradeRec], natural: &BTreeMap<String, f64>, since: Option<i32>, now: i64) -> (Verdict, Option<i32>) {
    let gains = day_gains(replay, natural);
    let v = decide(&gains, replay, live, since, now);
    let since = since.or_else(|| if v.active() { gains.last().map(|g| g.day) } else { None });
    (v, since)
}

/// Share of each kind of day among the stored days.
pub fn natural_shares(kinds: impl Iterator<Item = &'static str>) -> BTreeMap<String, f64> {
    let all: Vec<&str> = kinds.collect();
    let mut m = BTreeMap::new();
    for k in &all {
        *m.entry(k.to_string()).or_insert(0.0) += 1.0 / all.len() as f64;
    }
    m
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::curve::Rng;

    fn t(day: i32, lane: &str, ret: f64, vote: &str) -> TradeRec {
        TradeRec { src: "replay".into(), day, lane: lane.into(), symbol: "SPY".into(), entry_ms: 0, exit_ms: 0, entry_px: 1.0, exit_px: 1.0, shares: 1.0, fees: 0.0, pnl: ret, ret, reason: String::new(), vote: vote.into(), regime: "calm".into(), slip_bps: None }
    }

    /// 200 days of 6 trades. With `skill` the vote knows the winners, otherwise it is random.
    fn days(skill: bool, seed: u64) -> Vec<TradeRec> {
        let mut rng = Rng::new(seed);
        let mut v = vec![];
        for d in 0..200 {
            for k in 0..6 {
                let ret = (rng.f64() - 0.48) * 0.01;
                let good = if skill { ret > 0.0 } else { rng.f64() > 0.5 };
                v.push(t(d, if k < 3 { "a" } else { "b" }, ret, if good { "boost" } else { "skip" }));
            }
        }
        v
    }

    fn verdict(trades: &[TradeRec]) -> Verdict {
        run(trades, &[], &BTreeMap::new(), None, 5).0
    }

    #[test]
    fn a_planted_signal_goes_active_and_noise_does_not() {
        let v = verdict(&days(true, 3));
        assert!(v.active() && v.mean_gain > 0.0 && v.test_days >= 60, "{v:?}");
        for seed in [1u64, 2, 3, 4, 5] {
            let v = verdict(&days(false, seed));
            assert!(!v.active(), "seed {seed}: {v:?}");
        }
    }

    #[test]
    fn cutting_every_trade_of_a_losing_lane_is_not_skill() {
        let mut rng = Rng::new(9);
        let trades: Vec<TradeRec> = (0..200).flat_map(|d| (0..4).map(|_| t(d, "a", (rng.f64() - 0.5) * 0.004 - 0.002, "reduce")).collect::<Vec<_>>()).collect();
        let v = verdict(&trades);
        assert!(!v.active() && v.mean_gain.abs() < 0.02, "{v:?}");
    }

    #[test]
    fn a_vote_that_only_loses_less_stays_in_shadow() {
        let mut v = days(true, 3);
        for x in v.iter_mut() {
            x.ret -= 0.02; // every trade now loses, the vote still ranks them
        }
        let v = verdict(&v);
        assert!(!v.active() && v.reason.contains("still lost money"), "{v:?}");
    }

    #[test]
    fn too_few_days_later_days_and_real_trades_can_keep_it_in_shadow() {
        let trades = days(true, 3);
        assert!(verdict(&trades[..200]).reason.contains("Not enough"));
        let gains: Vec<DayGain> = (0..150).map(|d| DayGain { day: d, gain: if d < 120 { 0.002 } else { -0.0001 }, voted: 0.001 }).collect();
        assert!(decide(&gains, &[], &[], None, 0).active());
        let v = decide(&gains, &[], &[], Some(119), 0);
        assert!(!v.active() && v.reason.contains("did not hold"), "{v:?}");
        let live: Vec<TradeRec> = (0..40).map(|_| t(1, "a", -0.05, "boost")).collect();
        let v = run(&trades, &live, &BTreeMap::new(), None, 0).0;
        assert!(!v.active() && v.reason.contains("real paper trades"), "{v:?}");
        // the first switch on is remembered
        assert_eq!(run(&trades, &[], &BTreeMap::new(), None, 0).1, Some(199));
        assert_eq!(run(&trades, &[], &BTreeMap::new(), Some(7), 0).1, Some(7));
        assert!(!Verdict::shadow("x").active());
        assert!(!Verdict { status: "active".into(), gate: 1, ..Default::default() }.active(), "a verdict of the old test does not count");
        assert!(!Verdict { status: "active".into(), replay_model: REPLAY_MODEL - 1, ..Verdict::shadow("") }.active(), "nor one from older replay fills");
    }

    #[test]
    fn days_are_weighted_back_to_how_common_their_kind_is() {
        let mut trades = days(true, 3);
        for x in trades.iter_mut().filter(|x| x.day % 2 == 0) {
            x.regime = "crash".into();
        }
        let natural: BTreeMap<String, f64> = [("calm".to_string(), 0.9), ("crash".to_string(), 0.1)].into();
        let plain = day_gains(&trades, &BTreeMap::new());
        let weighted = day_gains(&trades, &natural);
        let ratio = |day: i32| {
            let i = plain.iter().position(|g| g.day == day && g.gain != 0.0).unwrap();
            weighted[i].gain / plain[i].gain
        };
        assert!((ratio(21) - 1.8).abs() < 0.05 && (ratio(20) - 0.2).abs() < 0.01, "{} {}", ratio(21), ratio(20));
        assert_eq!(natural_shares(["calm", "calm", "crash", "calm"].into_iter())["crash"], 0.25);
    }
}
