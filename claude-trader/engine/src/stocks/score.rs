//! A lane's result per trade in basis points, and what it would have been with less or more slippage than was charged.
//! Live paper trades and replayed trades are always scored apart.

use serde::{Deserialize, Serialize};

/// Slippage per side, in basis points, that every lane is also reported at.
pub const SLIP_LEVELS: [f64; 3] = [0.5, 2.0, 4.0];

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Score {
    pub trades: u32,
    /// Average result per trade after all costs, in basis points of the money in the trade.
    pub net_bps: Option<f64>,
    /// The same at `SLIP_LEVELS` slippage per side. None when no trade recorded what it was charged.
    pub at_slip: Option<[f64; 3]>,
    /// Trades that recorded their slippage (the ones `at_slip` is made from).
    pub slip_trades: u32,
}

/// From (net return as a fraction, slippage charged on both sides together in basis points, weight).
pub fn score(trades: impl Iterator<Item = (f64, Option<f64>, f64)>) -> Score {
    let (mut n, mut w, mut net) = (0u32, 0.0, 0.0);
    let (mut sn, mut sw, mut snet, mut used) = (0u32, 0.0, 0.0, 0.0);
    for (ret, slip, weight) in trades {
        n += 1;
        w += weight;
        net += weight * ret * 1e4;
        if let Some(s) = slip {
            sn += 1;
            sw += weight;
            snet += weight * ret * 1e4;
            used += weight * s;
        }
    }
    Score {
        trades: n,
        net_bps: (w > 0.0).then(|| net / w),
        at_slip: (sw > 0.0).then(|| SLIP_LEVELS.map(|l| (snet + used) / sw - 2.0 * l)),
        slip_trades: sn,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn less_slippage_adds_back_what_was_charged_and_more_takes_it_away() {
        // two trades, +10 and -4 bps after costs, both charged 2 bps a side
        let s = score([(0.001, Some(4.0), 1.0), (-0.0004, Some(4.0), 1.0)].into_iter());
        assert_eq!(s.trades, 2);
        assert!((s.net_bps.unwrap() - 3.0).abs() < 1e-9);
        let a = s.at_slip.unwrap();
        assert!((a[0] - 6.0).abs() < 1e-9 && (a[1] - 3.0).abs() < 1e-9 && (a[2] + 1.0).abs() < 1e-9, "{a:?}");
        // weights count, and a trade without a recorded slippage is left out of the sensitivity only
        let s = score([(0.001, Some(4.0), 3.0), (-0.001, None, 1.0)].into_iter());
        assert!((s.net_bps.unwrap() - 5.0).abs() < 1e-9 && (s.at_slip.unwrap()[1] - 10.0).abs() < 1e-9 && s.slip_trades == 1);
        assert_eq!(score(std::iter::empty()), Score::default());
    }
}
