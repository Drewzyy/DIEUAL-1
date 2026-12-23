//! Pattern memory, step two: find the past 5 minute scenarios that look most like now and read off what usually came next.
//! A nearest neighbour search over a normalised vector, one best match per past day (so the answer counts days, not neighbouring
//! slots of the same day), weighted by closeness and by age. Everything is in memory and bounded; nothing here can see a day that
//! is not at least `purge_days` before the day being asked about, and the normalisation (mean and spread of each number) is also
//! fitted only on those earlier days.

use super::calendar;
use super::features::{dequant, out_pct, quant_of, Row, NF, NOUT};

/// Fixed in code, not tuned on the data they are checked against.
pub const K: usize = 50;
pub const HALF_LIFE_DAYS: f64 = 730.0;
pub const PURGE_DAYS: i32 = 3;
pub const MIN_ROWS: usize = 400;
pub const MIN_ESS: f64 = 15.0;
/// The paper ledger's round trip on SPY and QQQ in percent: slippage on both sides (`SlipModel::core_etf_bps`), the spread and fees.
pub const COST_PCT: f32 = 0.05;
pub const MAX_ROWS: usize = 600_000;
const SLOT_WINDOW: i32 = 12;
/// How much each number counts in the distance. News is 0 because history has no news. The regime numbers count more.
pub const WEIGHTS: [f32; NF] = [0.7, 1.0, 1.0, 1.0, 1.0, 0.8, 0.9, 1.0, 1.2, 0.6, 0.8, 0.8, 1.5, 1.5, 1.5, 1.5, 0.0];
/// Horizon the headline numbers use (index into the forward outcomes): +30 minutes.
pub const HEAD: usize = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Vote {
    Boost,
    Neutral,
    Reduce,
    Skip,
}

impl Vote {
    pub fn text(&self) -> &'static str {
        match self {
            Vote::Boost => "boost",
            Vote::Neutral => "neutral",
            Vote::Reduce => "reduce",
            Vote::Skip => "skip",
        }
    }
    pub fn parse(s: &str) -> Option<Vote> {
        match s {
            "boost" => Some(Vote::Boost),
            "neutral" => Some(Vote::Neutral),
            "reduce" => Some(Vote::Reduce),
            "skip" => Some(Vote::Skip),
            _ => None,
        }
    }
    /// How a position size is changed (skip means no trade).
    pub fn size_mult(&self) -> f64 {
        match self {
            Vote::Boost => 1.25,
            Vote::Neutral => 1.0,
            Vote::Reduce => 0.5,
            Vote::Skip => 0.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Similar {
    pub date: String,
    /// New York clock time of the matched slot.
    pub time: String,
    pub distance: f32,
    /// What followed, in percent: +30 minutes and to the close.
    pub after30: f32,
    pub to_close: f32,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MatchOut {
    pub used: usize,
    /// Effective sample size: how many equally weighted days the weighted answer is worth.
    pub ess: f64,
    /// Expected move in percent after +15, +30, +60 minutes and to the close.
    pub expected: [f32; 4],
    /// Share of the matched days where a long made more than the cost after 30 minutes.
    pub win_prob: f32,
    pub exp_best: f32,
    pub exp_worst: f32,
    pub similar: Vec<Similar>,
}

pub struct Index {
    rows: Vec<Row>,
    days: Vec<i32>,
    starts: Vec<usize>,
    /// Running sums over rows (dequantised) at each day boundary: sum[m] covers the first m days.
    sum: Vec<[f64; NF]>,
    sq: Vec<[f64; NF]>,
}

impl Index {
    pub fn build(mut rows: Vec<Row>, max_rows: usize) -> Index {
        rows.sort_by_key(|r| (r.day, r.slot));
        if rows.len() > max_rows {
            let cut = rows.len() - max_rows;
            rows.drain(..cut);
        }
        let mut days = vec![];
        let mut starts = vec![];
        let mut sum = vec![[0.0; NF]];
        let mut sq = vec![[0.0; NF]];
        let (mut s, mut q) = ([0.0f64; NF], [0.0f64; NF]);
        for (i, r) in rows.iter().enumerate() {
            if days.last() != Some(&r.day) {
                if !days.is_empty() {
                    sum.push(s);
                    sq.push(q);
                }
                days.push(r.day);
                starts.push(i);
            }
            let f = dequant(&r.v);
            for j in 0..NF {
                s[j] += f[j] as f64;
                q[j] += (f[j] as f64) * (f[j] as f64);
            }
        }
        if !days.is_empty() {
            sum.push(s);
            sq.push(q);
        }
        Index { rows, days, starts, sum, sq }
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }
    pub fn day_count(&self) -> usize {
        self.days.len()
    }
    pub fn bytes(&self) -> usize {
        self.rows.len() * std::mem::size_of::<Row>() + self.days.len() * (4 + 8 + 2 * NF * 8)
    }
    pub fn first_day(&self) -> Option<i32> {
        self.days.first().copied()
    }
    pub fn last_day(&self) -> Option<i32> {
        self.days.last().copied()
    }

    fn upto(&self, m: usize) -> usize {
        if m >= self.starts.len() { self.rows.len() } else { self.starts[m] }
    }

    /// Find the nearest past scenarios to `x` (feature units, from `slot_features`) for a question asked on `as_of_day`,
    /// at 5 minute slot `slot`. Only days before `as_of_day - purge_days` count.
    pub fn query(&self, x: &[f32; NF], slot: u8, as_of_day: i32, purge_days: i32, k: usize) -> Option<MatchOut> {
        let m = self.days.partition_point(|d| *d < as_of_day - purge_days);
        let end = self.upto(m);
        if end < MIN_ROWS || m == 0 {
            return None;
        }
        let n = end as f64;
        let mut inv = [0.0f32; NF];
        let mut mean = [0.0f32; NF];
        for j in 0..NF {
            let mu = self.sum[m][j] / n;
            let var = (self.sq[m][j] / n - mu * mu).max(1e-12);
            mean[j] = mu as f32;
            inv[j] = (1.0 / var.sqrt()) as f32;
        }
        let xs: Vec<f32> = (0..NF).map(|j| (x[j] - mean[j]) * inv[j]).collect();
        let mut best: Vec<(f32, usize)> = Vec::with_capacity(m);
        for d in 0..m {
            let (a, b) = (self.starts[d], self.upto(d + 1));
            let mut bd = f32::MAX;
            let mut bi = usize::MAX;
            for i in a..b {
                let r = &self.rows[i];
                if (r.slot as i32 - slot as i32).abs() > SLOT_WINDOW {
                    continue;
                }
                let mut acc = 0.0f32;
                for j in 0..NF {
                    let w = WEIGHTS[j];
                    if w == 0.0 {
                        continue;
                    }
                    let dv = xs[j] - (r.v[j] as f32 / quant_of(j) - mean[j]) * inv[j];
                    acc += w * dv * dv;
                    if acc >= bd {
                        break;
                    }
                }
                if acc < bd {
                    bd = acc;
                    bi = i;
                }
            }
            if bi != usize::MAX {
                best.push((bd, bi));
            }
        }
        if best.len() < k.min(20).max(5) {
            return None;
        }
        best.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
        best.truncate(k);
        let h = best.last().map(|b| b.0).unwrap_or(1.0).max(1e-3);
        let (mut sw, mut sw2) = (0.0f64, 0.0f64);
        let mut exp = [0.0f64; NOUT];
        let mut win = 0.0f64;
        let mut ws: Vec<(f64, usize, f32)> = vec![];
        for (d, i) in &best {
            let r = &self.rows[*i];
            let age = (as_of_day - r.day).max(0) as f64;
            let w = (-(*d / h) as f64).exp() * 0.5f64.powf(age / HALF_LIFE_DAYS);
            sw += w;
            sw2 += w * w;
            for o in 0..NOUT {
                exp[o] += w * out_pct(r.f[o]) as f64;
            }
            if out_pct(r.f[HEAD]) > COST_PCT {
                win += w;
            }
            ws.push((w, *i, *d));
        }
        if sw <= 0.0 {
            return None;
        }
        ws.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
        let similar = ws
            .iter()
            .take(5)
            .map(|(_, i, d)| {
                let r = &self.rows[*i];
                let date = calendar::civil_from_days(r.day as i64);
                let minute = 570 + (r.slot as u16 + 1) * 5;
                Similar { date: calendar::date_string(date), time: format!("{:02}:{:02}", minute / 60, minute % 60), distance: *d, after30: out_pct(r.f[1]), to_close: out_pct(r.f[3]) }
            })
            .collect();
        Some(MatchOut {
            used: best.len(),
            ess: sw * sw / sw2.max(1e-12),
            expected: [(exp[0] / sw) as f32, (exp[1] / sw) as f32, (exp[2] / sw) as f32, (exp[3] / sw) as f32],
            win_prob: (win / sw) as f32,
            exp_best: (exp[4] / sw) as f32,
            exp_worst: (exp[5] / sw) as f32,
            similar,
        })
    }
}

/// The vote. Thresholds are fixed here and were not tuned on any data.
pub fn vote_of(o: &MatchOut) -> Vote {
    if o.ess < MIN_ESS {
        return Vote::Neutral;
    }
    let e = o.expected[HEAD];
    if o.win_prob >= 0.60 && e > 2.0 * COST_PCT {
        Vote::Boost
    } else if o.win_prob <= 0.40 && e < 0.0 {
        Vote::Skip
    } else if o.win_prob < 0.48 || e < 0.0 {
        Vote::Reduce
    } else {
        Vote::Neutral
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::curve::Rng;

    pub fn quant(j: usize, v: f32) -> i16 {
        (v * quant_of(j)).round() as i16
    }

    /// Fake scenarios: `days` days of 20 slots. Feature 0 is random; if `signal` the +30 minute outcome follows it.
    pub fn fake_rows(days: i32, signal: bool, seed: u64) -> Vec<Row> {
        let mut rng = Rng::new(seed);
        let mut rows = vec![];
        for d in 0..days {
            for s in 0..20u8 {
                let mut v = [0i16; NF];
                let x0 = (rng.f64() as f32 - 0.5) * 2.0;
                v[0] = quant(0, x0);
                v[1] = quant(1, (rng.f64() as f32 - 0.5) * 2.0);
                v[8] = quant(8, (s as f32 + 1.0) / 78.0);
                v[12] = quant(12, 0.5);
                let noise = (rng.f64() as f32 - 0.5) * 0.4;
                let m30 = if signal { x0 * 0.3 + noise } else { noise };
                let mut f = [0i16; NOUT];
                f[1] = (m30 * 100.0).round() as i16;
                f[3] = f[1];
                rows.push(Row { day: 10_000 + d, slot: s + 1, v, f });
            }
        }
        rows
    }

    fn query(idx: &Index, x0: f32, as_of: i32) -> Option<MatchOut> {
        let mut x = [0.0f32; NF];
        x[0] = x0;
        x[8] = 11.0 / 78.0;
        x[12] = 0.5;
        idx.query(&x, 10, as_of, PURGE_DAYS, K)
    }

    #[test]
    fn a_planted_pattern_is_found_and_noise_gives_no_edge() {
        let idx = Index::build(fake_rows(400, true, 5), MAX_ROWS);
        let up = query(&idx, 0.9, 10_400).unwrap();
        let dn = query(&idx, -0.9, 10_400).unwrap();
        assert!(up.expected[1] > 0.1 && up.win_prob > 0.8, "{up:?}");
        assert!(dn.expected[1] < -0.1 && dn.win_prob < 0.2, "{dn:?}");
        assert_eq!(vote_of(&up), Vote::Boost);
        assert_eq!(vote_of(&dn), Vote::Skip);
        assert!(up.ess > MIN_ESS && up.used == K && up.similar.len() == 5);
        let noise = Index::build(fake_rows(400, false, 5), MAX_ROWS);
        let n = query(&noise, 0.9, 10_400).unwrap();
        assert!(n.expected[1].abs() < 0.1, "{n:?}");
    }

    #[test]
    fn the_matcher_cannot_see_the_asked_day_or_the_purge_gap_or_anything_later() {
        let rows = fake_rows(300, true, 9);
        let asked = 10_200;
        let a = query(&Index::build(rows.clone(), MAX_ROWS), 0.5, asked).unwrap();
        let mut changed = rows.clone();
        for r in changed.iter_mut().filter(|r| r.day >= asked - PURGE_DAYS) {
            r.f = [30_000; NOUT];
            r.v = [20_000; NF];
        }
        let b = query(&Index::build(changed, MAX_ROWS), 0.5, asked).unwrap();
        assert_eq!(a, b, "future rows changed the answer");
        let mut inside = rows.clone();
        for r in inside.iter_mut().filter(|r| r.day == asked - PURGE_DAYS - 1) {
            r.v[0] = quant(0, 0.5);
            r.f = [20_000; NOUT];
        }
        let c = query(&Index::build(inside, MAX_ROWS), 0.5, asked).unwrap();
        assert_ne!(a, c);
    }

    #[test]
    fn too_little_history_gives_no_answer_and_memory_is_bounded() {
        let small = Index::build(fake_rows(5, true, 1), MAX_ROWS);
        assert!(query(&small, 0.5, 10_100).is_none());
        let big = Index::build(fake_rows(300, true, 1), 1_000);
        assert_eq!(big.len(), 1_000);
        assert!(big.bytes() < 150_000_000);
        assert!(big.first_day().unwrap() > 10_000);
        let low_ess = MatchOut { used: 3, ess: 3.0, expected: [1.0; 4], win_prob: 0.9, exp_best: 1.0, exp_worst: -1.0, similar: vec![] };
        assert_eq!(vote_of(&low_ess), Vote::Neutral, "a thin sample never moves a trade");
        assert_eq!(Vote::Skip.size_mult(), 0.0);
        assert_eq!(Vote::parse("reduce"), Some(Vote::Reduce));
    }
}
