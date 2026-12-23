//! Two yardsticks for the lanes, worked out from stored minute bars: a long only lane can look good just because the market rose.
//! The control buys at random minutes with the opening range lanes' stop and holds to the same flatten time. Buy and hold buys at
//! the 9:30 open and sells 5 minutes before the close. Both pay the same spread, slippage and fees as the lanes. They are only
//! computed: no money, no position, no lane limit and no learning is touched by them.

use super::calendar::{self, Calendar};
use super::indicators::{self as ind, Bar};
use super::ledger::MIN_ORDER_USD;
use super::settings::Settings;
use crate::curve::Rng;
use serde::{Deserialize, Serialize};

/// Random entry minutes drawn per symbol and day: one draw is mostly noise, many show what buying blindly earns.
pub const DRAWS: u32 = 20;

/// One side of the comparison (live paper days, or replayed days).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Side {
    pub days: u32,
    /// Average result of one random entry after costs, in basis points.
    pub control_bps: Option<f64>,
    /// Average result of one day of buy and hold inside the session after costs, in basis points.
    pub hold_bps: Option<f64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Compare {
    pub live: Side,
    pub replay: Side,
}

/// (control, buy and hold) of one symbol's day as fractions, from that day's regular session minutes and the daily bars before it.
/// None when the day has no 9:30 bar or ends too early to be sold at the flatten time.
pub fn day_result(bars: &[Bar], daily_before: &[Bar], day: i32, sym: &str, s: &Settings) -> Option<(f64, f64)> {
    let date = calendar::civil_from_days(day as i64);
    let (open_min, close_min) = Calendar::default().hours(date)?;
    let open = calendar::utc_ms_for(date, open_min);
    let exit_t = calendar::utc_ms_for(date, close_min) - s.flatten_minutes_before_close * 60_000;
    let first = bars.first().filter(|b| b.t == open)?;
    let out = bars.iter().find(|b| b.t >= exit_t && b.t < exit_t + 3 * 60_000)?;
    let bps = s.slip.bps_for(sym);
    let notional = (s.start_cash * s.size_pct / 100.0).max(MIN_ORDER_USD);
    // the same synthetic spread and slippage as a replayed lane trade
    let buy = |p: f64| p * (1.0 + bps.max(1.0) / 2e4) * (1.0 + bps / 1e4);
    let net = |entry: f64, sell_at: f64| {
        let exit = sell_at * (1.0 - bps.max(1.0) / 2e4) * (1.0 - bps / 1e4);
        let shares = notional / entry;
        (exit * shares - s.fees.sell_fees(shares, exit * shares) - notional) / notional
    };
    let hold = net(buy(first.o), out.o);
    let atr = ind::atr(&daily_before[daily_before.len().saturating_sub(40)..], 14);
    let seed = sym.bytes().fold(day as u64 ^ 0xC0_1D, |a, c| a.wrapping_mul(1_000_003) ^ c as u64);
    let mut rng = Rng::new(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
    // entries from 9:35 to half an hour before the close
    let (lo, hi) = (5u32, (close_min - open_min - 30) as u32);
    let (mut sum, mut n) = (0.0, 0u32);
    for _ in 0..DRAWS {
        let at = open + rng.range_u32(lo, hi) as i64 * 60_000;
        let i = bars.partition_point(|b| b.t < at);
        let Some(e) = bars.get(i).filter(|b| b.t < at + 3 * 60_000) else { continue };
        let entry = buy(e.o);
        let stop = atr.map(|a| entry - s.params.orb_atr_cap * a).unwrap_or(entry * 0.99);
        let hit = bars[i..].iter().take_while(|b| b.t < out.t).find(|b| b.l <= stop);
        // a bar that opens under the stop sells there, not at the stop
        sum += net(entry, hit.map(|b| b.o.min(stop)).unwrap_or(out.o));
        n += 1;
    }
    (n > 0).then(|| (sum / n as f64, hold))
}

/// Average (control, hold) over days with a weight each.
pub fn side(days: impl Iterator<Item = (i32, f64, f64, f64)>) -> Side {
    let (mut seen, mut w, mut c, mut h) = (std::collections::BTreeSet::new(), 0.0, 0.0, 0.0);
    for (day, control, hold, weight) in days {
        seen.insert(day);
        w += weight;
        c += weight * control;
        h += weight * hold;
    }
    Side { days: seen.len() as u32, control_bps: (w > 0.0).then(|| c / w * 1e4), hold_bps: (w > 0.0).then(|| h / w * 1e4) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stocks::calendar::utc_ms_for;

    const DAY: i32 = 20_803; // Wednesday 2026-12-16

    fn bars(drift: f64) -> Vec<Bar> {
        (0..390).map(|i| {
            let o = 500.0 + drift * i as f64;
            Bar { t: utc_ms_for((2026, 12, 16), 570) + i * 60_000, o, h: o + 0.05, l: o - 0.05, c: o + drift, v: 1000.0 }
        }).collect()
    }

    #[test]
    fn a_flat_day_loses_the_round_trip_and_a_rising_day_pays_buy_and_hold_more_than_the_average_random_entry() {
        let s = Settings::default();
        let (c, h) = day_result(&bars(0.0), &[], DAY, "SPY", &s).unwrap();
        assert!((h * 1e4 + 6.2).abs() < 0.3 && (c - h).abs() < 1e-6, "{c} {h}");
        let (c, h) = day_result(&bars(0.01), &[], DAY, "SPY", &s).unwrap();
        assert!(h > c && c > 0.0, "{c} {h}");
        // the same day and symbol always draw the same minutes
        assert_eq!(day_result(&bars(0.01), &[], DAY, "SPY", &s), Some((c, h)));
    }

    #[test]
    fn a_stop_cuts_the_control_but_not_buy_and_hold_and_a_partial_day_is_skipped() {
        let s = Settings::default();
        let daily: Vec<Bar> = (0..20).map(|i| Bar { t: i, o: 500.0, h: 501.0, l: 499.0, c: 500.0, v: 1.0 }).collect();
        // down 4 cents a minute: every random entry hits its stop about one dollar lower
        let (c, h) = day_result(&bars(-0.04), &daily, DAY, "SPY", &s).unwrap();
        assert!(h < -0.03 && c > -0.004 && c < -0.001, "{c} {h}");
        assert!(day_result(&bars(0.0)[1..], &daily, DAY, "SPY", &s).is_none(), "no open bar");
        assert!(day_result(&bars(0.0)[..300], &daily, DAY, "SPY", &s).is_none(), "nothing to sell into at the end");
        let x = side([(1, 0.001, 0.002, 1.0), (1, 0.003, 0.0, 1.0)].into_iter());
        assert_eq!(x.days, 1);
        assert!((x.control_bps.unwrap() - 20.0).abs() < 1e-9 && (x.hold_bps.unwrap() - 10.0).abs() < 1e-9);
    }
}
