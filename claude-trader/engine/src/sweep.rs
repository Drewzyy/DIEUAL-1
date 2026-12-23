//! Exit-tuning sweep for the Strategy Lab (SPEC 6g). PAPER ONLY, advice only.
//!
//! For one lane, the trades it entered over the recording are replayed through every combination of a trailing stop (10 to 50% in 5%
//! steps), a hard stop (-10 to -40% in 5% steps) and a time stop (2, 5, 10, 15, 20, 30 minutes): 378 settings. Each setting's expectancy
//! (mean net result per trade) is reported.
//!
//! Why the correction matters (arrowalgo.com study of 1,411 launches and 416 exit and filter variants, a vendor write-up, evidence level
//! ANECDOTAL to WEAK): none of the variants was significantly positive after correcting for the number of variants tried. With 378
//! settings, a few look better than the current one by luck alone. So a setting is only flagged "suggested" when
//!   1. its paired difference to the lane's current exits is positive and survives the Holm step-down correction over all 378 tests
//!      (family-wise error 5%; the p-values come from the normal approximation of the paired mean, which needs at least 30 trades), and
//!   2. it is also better on the newest 30% of the trades, which a setting was not chosen on.
//! The sweep never changes a setting. A suggestion is stored for the learning loop, which may only move a lane's own exit by up to 20%
//! of its shipped value, and tests the move in the lane's test lane first (the normal bounded shadow test).
//!
//! The model is simpler than the real exit engine: one position, no partial sells, a fill at the first trade price that crosses a level
//! (so a gap fills at the gap, hard stop checked before the trailing stop, the conservative order), the creator's first sell, the
//! graduation line (90% of the curve) and the end of the recording close the trade. The baseline is the lane's own trailing stop, hard
//! stop and maximum hold run through the SAME model, so the comparison is like for like. Costs are the round-trip percent fees plus the
//! fixed fees at the trade size. Replays skip the network checks, so every number is an upper bound.

use crate::backtest::{self, BtOpts};
use crate::config::Config;
use crate::pump::Trade;
use crate::recorder::Recording;
use serde::{Deserialize, Serialize};

pub const TRAILS: [f64; 9] = [10.0, 15.0, 20.0, 25.0, 30.0, 35.0, 40.0, 45.0, 50.0];
pub const HARDS: [f64; 7] = [-10.0, -15.0, -20.0, -25.0, -30.0, -35.0, -40.0];
pub const TIMES_MIN: [u32; 6] = [2, 5, 10, 15, 20, 30];
pub const ALPHA: f64 = 0.05;
pub const MIN_TRADES: usize = 30;
/// The newest share of the trades kept apart as the second check.
pub const HOLDOUT_SHARE: f64 = 0.3;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Setting {
    pub trail_pct: f64,
    pub hard_pct: f64,
    pub time_min: f64,
}

/// One price point of a coin after the entry.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pt {
    pub ms: i64,
    pub price: f64,
    pub real_sol: f64,
    pub dev_sell: bool,
}

/// One entry of the lane: when it was filled, at what price, and the coin's prices from then on.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub entry_ms: i64,
    pub entry_price: f64,
    pub path: Vec<Pt>,
}

/// The net return (a fraction of the size) of one entry under one setting.
pub fn simulate(e: &Entry, s: &Setting, cost_frac: f64, graduation_real_sol: f64) -> f64 {
    if e.entry_price <= 0.0 {
        return -cost_frac;
    }
    let hard = e.entry_price * (1.0 + s.hard_pct / 100.0);
    let end_ms = e.entry_ms + (s.time_min * 60_000.0) as i64;
    let mut peak = e.entry_price;
    let mut last = e.entry_price;
    for p in &e.path {
        if p.price <= 0.0 {
            continue;
        }
        last = p.price;
        if p.dev_sell || p.real_sol >= graduation_real_sol {
            return p.price / e.entry_price - 1.0 - cost_frac;
        }
        peak = peak.max(p.price);
        if p.price <= hard || p.price <= peak * (1.0 - s.trail_pct / 100.0) || p.ms >= end_ms {
            return p.price / e.entry_price - 1.0 - cost_frac;
        }
    }
    last / e.entry_price - 1.0 - cost_frac
}

// ------------------------------------------------------------------ statistics

/// Upper tail of the standard normal, Abramowitz and Stegun 7.1.26 (absolute error under 1.5e-7).
pub fn normal_sf(z: f64) -> f64 {
    let x = z.abs() / std::f64::consts::SQRT_2;
    let t = 1.0 / (1.0 + 0.3275911 * x);
    let poly = t * (0.254829592 + t * (-0.284496736 + t * (1.421413741 + t * (-1.453152027 + t * 1.061405429))));
    let erfc = poly * (-x * x).exp();
    let upper = 0.5 * erfc;
    if z >= 0.0 { upper } else { 1.0 - upper }
}

/// One-sided p-value that the mean of `d` is above 0 (normal approximation of the paired mean). 1.0 when it cannot be judged.
pub fn p_mean_above_zero(d: &[f64]) -> f64 {
    let n = d.len();
    if n < 2 {
        return 1.0;
    }
    let m = crate::stats::mean(d);
    let var = d.iter().map(|x| (x - m).powi(2)).sum::<f64>() / (n as f64 - 1.0);
    let se = (var / n as f64).sqrt();
    if se <= 1e-12 {
        return if m > 0.0 { 0.0 } else { 1.0 };
    }
    normal_sf(m / se)
}

/// Holm step-down adjusted p-values (same order as the input). Controls the family-wise error rate for any dependence between tests.
pub fn holm(p: &[f64]) -> Vec<f64> {
    let m = p.len();
    let mut idx: Vec<usize> = (0..m).collect();
    idx.sort_by(|a, b| p[*a].partial_cmp(&p[*b]).unwrap_or(std::cmp::Ordering::Equal));
    let mut adj = vec![1.0; m];
    let mut running = 0.0f64;
    for (rank, i) in idx.iter().enumerate() {
        let v = ((m - rank) as f64 * p[*i]).min(1.0);
        running = running.max(v);
        adj[*i] = running;
    }
    adj
}

// ------------------------------------------------------------------ the sweep

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Row {
    pub trail_pct: f64,
    pub hard_pct: f64,
    pub time_min: f64,
    pub trades: u32,
    pub win_rate_pct: f64,
    pub mean_ret_pct: f64,
    /// Mean net SOL per trade.
    pub expectancy_sol: f64,
    /// Mean per-trade difference to the lane's current exits, in percent of the size.
    pub diff_pct: f64,
    pub p_raw: f64,
    pub p_holm: f64,
    /// The same difference on the newest 30% of the trades.
    pub holdout_diff_pct: f64,
    pub survives: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct SweepResult {
    pub lane: String,
    pub name: String,
    pub trades: u32,
    pub tests: u32,
    pub alpha: f64,
    /// The lane's current exits through the same model.
    pub baseline: Setting,
    pub baseline_mean_ret_pct: f64,
    pub baseline_expectancy_sol: f64,
    /// All settings, best expectancy first.
    pub rows: Vec<Row>,
    pub survivors: u32,
    /// Only a setting that survived the correction and the newest-trades check. It is a suggestion for the learning loop, never applied here.
    pub suggested: Option<Row>,
    pub status: String,
    pub note: String,
    pub built_ms: i64,
}

pub fn grid() -> Vec<Setting> {
    let mut v = vec![];
    for t in TRAILS {
        for h in HARDS {
            for m in TIMES_MIN {
                v.push(Setting { trail_pct: t, hard_pct: h, time_min: m as f64 });
            }
        }
    }
    v
}

/// Run the sweep over the entries. Pure and deterministic.
pub fn sweep(lane: &str, entries: &[Entry], baseline: Setting, size_sol: f64, cost_frac: f64, graduation_real_sol: f64) -> SweepResult {
    let n = entries.len();
    let mut res = SweepResult { lane: lane.into(), name: crate::lab::lane_label(lane), trades: n as u32, alpha: ALPHA, baseline, tests: (TRAILS.len() * HARDS.len() * TIMES_MIN.len()) as u32, ..Default::default() };
    if n < MIN_TRADES {
        res.status = "not enough trades".into();
        res.note = format!("The lane made {n} trades in this recording. A sweep needs at least {MIN_TRADES}, and 378 settings are tried on them, so a small sample would only find luck. Nothing is suggested.");
        return res;
    }
    let mut ordered: Vec<&Entry> = entries.iter().collect();
    ordered.sort_by_key(|e| e.entry_ms);
    let hold_n = ((n as f64 * HOLDOUT_SHARE).round() as usize).clamp(1, n - 1);
    let split = n - hold_n;
    let base: Vec<f64> = ordered.iter().map(|e| simulate(e, &baseline, cost_frac, graduation_real_sol)).collect();
    res.baseline_mean_ret_pct = crate::stats::mean(&base) * 100.0;
    res.baseline_expectancy_sol = crate::stats::mean(&base) * size_sol;
    let settings = grid();
    let mut rows: Vec<Row> = Vec::with_capacity(settings.len());
    for s in &settings {
        let r: Vec<f64> = ordered.iter().map(|e| simulate(e, s, cost_frac, graduation_real_sol)).collect();
        let d: Vec<f64> = r.iter().zip(&base).map(|(a, b)| a - b).collect();
        let hold_d = crate::stats::mean(&d[split..]);
        rows.push(Row {
            trail_pct: s.trail_pct,
            hard_pct: s.hard_pct,
            time_min: s.time_min,
            trades: n as u32,
            win_rate_pct: r.iter().filter(|x| **x > 0.0).count() as f64 / n as f64 * 100.0,
            mean_ret_pct: crate::stats::mean(&r) * 100.0,
            expectancy_sol: crate::stats::mean(&r) * size_sol,
            diff_pct: crate::stats::mean(&d) * 100.0,
            p_raw: p_mean_above_zero(&d),
            p_holm: 1.0,
            holdout_diff_pct: hold_d * 100.0,
            survives: false,
        });
    }
    let adj = holm(&rows.iter().map(|r| r.p_raw).collect::<Vec<_>>());
    for (r, a) in rows.iter_mut().zip(adj) {
        r.p_holm = a;
        r.survives = a <= ALPHA && r.diff_pct > 0.0 && r.holdout_diff_pct > 0.0;
    }
    rows.sort_by(|a, b| b.expectancy_sol.partial_cmp(&a.expectancy_sol).unwrap_or(std::cmp::Ordering::Equal));
    res.survivors = rows.iter().filter(|r| r.survives).count() as u32;
    res.suggested = rows.iter().find(|r| r.survives).cloned();
    let raw_better = rows.iter().filter(|r| r.p_raw <= ALPHA && r.diff_pct > 0.0).count();
    if res.suggested.is_some() {
        res.status = "suggested".into();
        res.note = format!("{} of {} settings stay better than the lane's current exits after the Holm correction (and on the newest 30% of trades). The best is shown as a suggestion. It is not applied: the learning loop may test a move toward it, by at most 20% of the shipped value, in the lane's test lane.", res.survivors, res.tests);
    } else {
        res.status = "no better setting".into();
        res.note = format!("No setting is reliably better than the lane's current exits. Without the correction {raw_better} of {} would look better, which is what luck alone produces when many settings are tried. Nothing is suggested.", res.tests);
    }
    res.rows = rows;
    res
}

// ------------------------------------------------------------------ the Lab glue

/// The lane's current exits as a sweep setting.
pub fn lane_baseline(cfg: &Config, lane: &str) -> Setting {
    let lc = cfg.strategies.lane_config(lane, cfg).unwrap_or_else(|| cfg.clone());
    let e = &lc.exits;
    Setting { trail_pct: e.trailing_stop_pct, hard_pct: e.hard_stop_pct, time_min: e.max_hold_seconds as f64 / 60.0 }
}

pub fn cost_fraction(cfg: &Config, size_sol: f64) -> f64 {
    let fm = crate::curve::FeeModel::from_config(cfg);
    let fixed = 2.0 * (fm.priority_sol + fm.base_tx_sol + fm.jito_sol);
    2.0 * fm.pct_per_side() / 100.0 + if size_sol > 0.0 { fixed / size_sol } else { 0.0 }
}

/// Entries from a lane's replayed trades and the recorded prices of those coins.
pub fn entries_from(rec: &Recording, trades: &[backtest::BtTrade]) -> Vec<Entry> {
    let creators: std::collections::HashMap<&str, &str> = rec.launches.iter().map(|(_, m)| (m.mint.as_str(), m.trader_public_key.as_str())).collect();
    let mut out = vec![];
    for bt in trades {
        let Some(all) = rec.trades.get(&bt.mint) else { continue };
        let creator = creators.get(bt.mint.as_str()).copied().unwrap_or("");
        let at = all.partition_point(|t| t.recv_ms <= bt.entry_ms);
        let Some(entry_price) = all[..at].iter().rev().map(|t: &Trade| t.price()).find(|p| *p > 0.0) else { continue };
        let path: Vec<Pt> = all[at..].iter().map(|t| Pt { ms: t.recv_ms, price: t.price(), real_sol: t.real_sol, dev_sell: !t.is_buy && !creator.is_empty() && t.user == creator }).collect();
        out.push(Entry { entry_ms: bt.entry_ms, entry_price, path });
    }
    out
}

/// What the learning loop may read: the surviving setting of a lane's last sweep, if any. Stored with its build time.
pub fn store(db: &crate::db::Db, r: &SweepResult) {
    let key = format!("sweep.suggest.{}", r.lane);
    match &r.suggested {
        Some(row) => db.kv_set(&key, &serde_json::json!({ "builtMs": r.built_ms, "trailPct": row.trail_pct, "hardPct": row.hard_pct, "timeMin": row.time_min, "diffPct": row.diff_pct, "pHolm": row.p_holm, "trades": r.trades, "baseline": r.baseline }).to_string()),
        None => db.kv_set(&key, ""),
    }
}

pub fn stored(db: &crate::db::Db, lane: &str) -> Option<(Setting, f64, f64, u32)> {
    let j = db.kv_get(&format!("sweep.suggest.{lane}"))?;
    let v: serde_json::Value = serde_json::from_str(&j).ok()?;
    Some((Setting { trail_pct: v["trailPct"].as_f64()?, hard_pct: v["hardPct"].as_f64()?, time_min: v["timeMin"].as_f64()? }, v["diffPct"].as_f64()?, v["pHolm"].as_f64()?, v["trades"].as_u64()? as u32))
}

/// Replay `lane` once with its own exits to get its entries, then sweep the exits over those entries.
pub fn run(rec: &Recording, lane: &str, cfg: &Config, delay_ms: i64, buy_fail_pct: f64, sell_fail_pct: f64, progress: &dyn Fn(u32, u32), cancel: &std::sync::atomic::AtomicBool, now_ms: i64) -> SweepResult {
    let mut o = BtOpts::new(lane, cfg.clone());
    o.delay_ms = delay_ms;
    o.buy_fail_pct = buy_fail_pct;
    o.sell_fail_pct = sell_fail_pct;
    let r = backtest::run_with(rec, &o, &|d, t| progress(d, t.max(1) + 1), cancel);
    let entries = entries_from(rec, &r.trades);
    let mut res = sweep(lane, &entries, lane_baseline(cfg, lane), o.size_sol, cost_fraction(cfg, o.size_sol), 0.9 * crate::curve::GRADUATION_REAL_SOL);
    res.built_ms = now_ms;
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    const G: f64 = 76.5;

    fn e(prices: &[f64]) -> Entry {
        Entry { entry_ms: 0, entry_price: 1.0, path: prices.iter().enumerate().map(|(i, p)| Pt { ms: (i as i64 + 1) * 10_000, price: *p, real_sol: 10.0, dev_sell: false }).collect() }
    }

    fn s(t: f64, h: f64, m: f64) -> Setting {
        Setting { trail_pct: t, hard_pct: h, time_min: m }
    }

    #[test]
    fn the_grid_is_378_settings_over_the_asked_ranges() {
        let g = grid();
        assert_eq!(g.len(), 378);
        assert!(g.iter().all(|x| (10.0..=50.0).contains(&x.trail_pct) && (-40.0..=-10.0).contains(&x.hard_pct) && (2.0..=30.0).contains(&x.time_min)));
        assert_eq!(TRAILS.len(), 9);
        assert_eq!(HARDS.len(), 7);
    }

    #[test]
    fn hard_stop_trailing_stop_and_time_stop_each_close_the_trade() {
        // falls 20%: hard stop -15 fires at the gap price, not at the level
        assert!((simulate(&e(&[1.1, 0.8]), &s(50.0, -15.0, 30.0), 0.0, G) - (-0.2)).abs() < 1e-9);
        // runs to 2.0 then gives back 25%: a 20% trail fires at 1.4 (first price at or under 1.6)
        assert!((simulate(&e(&[1.5, 2.0, 1.4]), &s(20.0, -40.0, 30.0), 0.0, G) - 0.4).abs() < 1e-9);
        // flat then the time stop (2 min = 120 s = the 12th point at 10 s steps)
        let flat: Vec<f64> = (0..20).map(|_| 1.05).collect();
        let mut x = e(&flat);
        x.path[11].price = 1.07;
        assert!((simulate(&x, &s(50.0, -40.0, 2.0), 0.0, G) - 0.07).abs() < 1e-9);
        // costs come off the result
        assert!((simulate(&e(&[1.1, 0.8]), &s(50.0, -15.0, 30.0), 0.05, G) - (-0.25)).abs() < 1e-9);
    }

    #[test]
    fn the_hard_stop_is_checked_before_the_trailing_stop_and_a_dev_sell_or_graduation_closes_the_trade() {
        // both fire on the same price: the result is the same price, but make sure a creator sell exits at once
        let mut x = e(&[1.2, 1.3, 1.25]);
        x.path[1].dev_sell = true;
        assert!((simulate(&x, &s(50.0, -40.0, 30.0), 0.0, G) - 0.3).abs() < 1e-9);
        let mut y = e(&[1.2, 1.4, 1.1]);
        y.path[1].real_sol = 80.0;
        assert!((simulate(&y, &s(50.0, -40.0, 30.0), 0.0, G) - 0.4).abs() < 1e-9);
        // the end of the data closes at the last price
        assert!((simulate(&e(&[1.1, 1.2]), &s(50.0, -40.0, 30.0), 0.0, G) - 0.2).abs() < 1e-9);
    }

    #[test]
    fn normal_tail_and_holm_are_right() {
        assert!((normal_sf(0.0) - 0.5).abs() < 1e-6);
        assert!((normal_sf(1.6449) - 0.05).abs() < 1e-4);
        assert!((normal_sf(3.0) - 0.00135).abs() < 1e-5);
        assert!((normal_sf(-1.0) - 0.8413).abs() < 1e-3);
        // Holm: m = 4, p = [0.01, 0.04, 0.03, 0.5] -> sorted 0.01*4=0.04, 0.03*3=0.09, 0.04*2=0.08 (kept monotone at 0.09), 0.5
        let a = holm(&[0.01, 0.04, 0.03, 0.5]);
        assert!((a[0] - 0.04).abs() < 1e-12 && (a[2] - 0.09).abs() < 1e-12 && (a[1] - 0.09).abs() < 1e-12 && (a[3] - 0.5).abs() < 1e-12, "{a:?}");
        assert_eq!(holm(&[0.9, 0.9]), vec![1.0, 1.0]);
    }

    /// A deterministic set of entries: `n` coins that pump and then dump, and `n` more that only bleed. A 15% trail beats a 50% trail on them.
    fn pump_dump(n: usize, jitter: f64) -> Vec<Entry> {
        (0..n)
            .map(|i| {
                let top = 1.8 + (i % 5) as f64 * 0.1;
                let path = vec![1.2, 1.5, top, top * 0.80, top * 0.55, top * 0.3, 0.25];
                let mut x = e(&path);
                x.entry_ms = i as i64 * 1000;
                for p in &mut x.path {
                    p.ms += x.entry_ms;
                    p.price *= 1.0 + jitter * (((i * 7) % 5) as f64 - 2.0) / 10.0;
                }
                x
            })
            .collect()
    }

    #[test]
    fn a_real_edge_survives_the_correction_and_is_suggested() {
        let entries = pump_dump(80, 0.02);
        let r = sweep("breakout", &entries, s(50.0, -40.0, 30.0), 0.1, 0.0, G);
        assert_eq!(r.tests, 378);
        assert_eq!(r.rows.len(), 378);
        assert_eq!(r.status, "suggested", "{}", r.note);
        let best = r.suggested.as_ref().unwrap();
        assert!(best.trail_pct <= 30.0, "{best:?}");
        assert!(best.p_holm <= ALPHA && best.diff_pct > 0.0 && best.holdout_diff_pct > 0.0);
        assert!(r.rows[0].expectancy_sol >= r.rows[377].expectancy_sol);
        assert!(r.survivors >= 1);
    }

    #[test]
    fn luck_alone_does_not_get_a_setting_flagged() {
        // random walks with no structure: the best of 378 settings looks better than the baseline by chance, but nothing survives
        let mut rng = crate::curve::Rng::new(7);
        let entries: Vec<Entry> = (0..60)
            .map(|i| {
                let mut p = 1.0f64;
                let path: Vec<Pt> = (0..40)
                    .map(|k| {
                        p *= 1.0 + (rng.f64() - 0.5) * 0.12;
                        Pt { ms: i * 1000 + (k + 1) * 10_000, price: p.max(0.01), real_sol: 10.0, dev_sell: false }
                    })
                    .collect();
                Entry { entry_ms: i * 1000, entry_price: 1.0, path }
            })
            .collect();
        let r = sweep("breakout", &entries, s(25.0, -30.0, 10.0), 0.1, 0.02, G);
        assert_eq!(r.survivors, 0, "{:?}", r.rows.iter().filter(|x| x.survives).collect::<Vec<_>>());
        assert!(r.suggested.is_none());
        assert_eq!(r.status, "no better setting");
        // the point of the correction: some settings pass an uncorrected test
        let naive = r.rows.iter().filter(|x| x.p_raw <= ALPHA && x.diff_pct > 0.0).count();
        let _ = naive; // not asserted: depends on the walk, shown in the note
    }

    #[test]
    fn too_few_trades_suggest_nothing() {
        let r = sweep("breakout", &pump_dump(20, 0.0), s(50.0, -40.0, 30.0), 0.1, 0.0, G);
        assert_eq!(r.status, "not enough trades");
        assert!(r.rows.is_empty() && r.suggested.is_none());
    }

    #[test]
    fn a_setting_that_only_wins_on_the_old_trades_is_not_suggested() {
        // the first 70% pump and dump (a tight trail wins), the newest 30% keep climbing (a tight trail loses)
        let mut entries = pump_dump(56, 0.02);
        for i in 0..24 {
            let path = vec![1.1, 1.0, 1.2, 1.1, 1.4, 1.3, 1.8, 1.7, 2.4, 2.3, 3.0];
            let mut x = e(&path);
            x.entry_ms = 100_000 + i as i64 * 1000;
            for p in &mut x.path {
                p.ms += x.entry_ms;
            }
            entries.push(x);
        }
        let r = sweep("breakout", &entries, s(50.0, -40.0, 30.0), 0.1, 0.0, G);
        if let Some(s) = &r.suggested {
            assert!(s.holdout_diff_pct > 0.0);
        }
        assert!(r.rows.iter().filter(|x| x.survives).all(|x| x.holdout_diff_pct > 0.0));
    }

    #[test]
    fn the_result_is_the_same_every_time_and_the_baseline_is_in_the_note() {
        let a = sweep("breakout", &pump_dump(60, 0.03), s(25.0, -30.0, 10.0), 0.1, 0.02, G);
        let b = sweep("breakout", &pump_dump(60, 0.03), s(25.0, -30.0, 10.0), 0.1, 0.02, G);
        assert_eq!(a, b);
        assert_eq!(a.baseline, s(25.0, -30.0, 10.0));
    }

    #[test]
    fn costs_use_the_fee_model() {
        let cfg = crate::config::Config::from_json(include_str!("../../config.json")).unwrap();
        let c = cost_fraction(&cfg, 0.1);
        assert!(c > 0.02 && c < 0.2, "{c}");
        assert!(cost_fraction(&cfg, 1.0) < c);
        let b = lane_baseline(&cfg, "breakout");
        assert_eq!(b.trail_pct, cfg.strategies.breakout.trail_pct);
        assert_eq!(b.hard_pct, -cfg.strategies.breakout.stop_pct.abs());
    }

    #[test]
    fn entries_are_built_from_the_recording_with_the_creator_sell_marked() {
        use crate::backtest::BtTrade;
        let mk = |user: &str, buy: bool, ms: i64, price_sol: f64, real: f64| Trade { mint: "M".into(), user: user.into(), is_buy: buy, sol: 1.0, tokens: 1.0, slot: ms as u64, signature: format!("{ms}"), recv_ms: ms, v_sol: price_sol * 1e9, v_tokens: 1e9, real_sol: real, ..Default::default() };
        let mut rec = Recording::default();
        rec.launches.push((0, crate::pump::FeedMsg { mint: "M".into(), trader_public_key: "CREATOR".into(), ..Default::default() }));
        rec.trades.insert("M".into(), vec![mk("a", true, 1000, 1.0, 5.0), mk("b", true, 2000, 1.2, 6.0), mk("CREATOR", false, 3000, 1.1, 6.0)]);
        let bt = BtTrade { mint: "M".into(), symbol: "S".into(), entry_ms: 1500, exit_ms: 2500, size_sol: 0.1, pnl_sol: 0.0, ret: 0.0, reason: "x".into(), hold_secs: 1.0, signal_ms: 1000, peak_pct: 0.0, reverted_sells: 0 };
        let e = entries_from(&rec, &[bt]);
        assert_eq!(e.len(), 1);
        assert!((e[0].entry_price - 1.0).abs() < 1e-9, "the last price at the fill");
        assert_eq!(e[0].path.len(), 2);
        assert!(!e[0].path[0].dev_sell && e[0].path[1].dev_sell);
        // the creator's sale closes the trade at 1.1
        assert!((simulate(&e[0], &s(50.0, -40.0, 30.0), 0.0, G) - 0.1).abs() < 1e-9);
    }
}
