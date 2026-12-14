//! Coin lifecycle tracker (SPEC 4g). Every coin the trade feed sees keeps a small rolling state for its whole life on the curve,
//! whatever Scam Shield or the 60 s watch said: curve progress, a bounded price history, the peak, unique buyers, net SOL flow
//! windows and its age. The state is updated on every accepted trade in O(1) (amortised) and every part of it is bounded, so a
//! program-wide feed at 100+ messages a second stays cheap. Dead coins (no trade for `DEAD_MS`) and graduated coins are evicted
//! by `TradeStore::evict` unless something still holds them (an open position, a running watch).

use crate::curve::GRADUATION_REAL_SOL;
use crate::pump::Trade;
use std::collections::{HashSet, VecDeque};

/// A coin with no trade for this long is dead and is dropped (unless held).
pub const DEAD_MS: i64 = 30 * 60_000;
/// A graduated coin is dropped this long after its last curve trade (unless held).
pub const GRADUATED_LINGER_MS: i64 = 60_000;
/// Trades kept per coin. Older ones are dropped first (the lanes look at the recent part; the peak and buyers stay in `CoinLife`).
pub const MAX_TRADES_PER_COIN: usize = 4000;
/// Coins kept at most. Over this, the coins that traded longest ago go first.
pub const MAX_COINS: usize = 8_000;
/// Trades kept across ALL coins. Over this, the coins that traded longest ago go first, then the oldest trades of the busiest coins.
pub const MAX_TOTAL_TRADES: usize = 250_000;
/// Price points kept per coin (one per second at most).
pub const PRICE_POINTS: usize = 600;
/// Unique buyers counted per coin before the count stops growing (a bound on memory, far above any lane threshold).
pub const MAX_BUYERS: usize = 5000;
/// The longest net-flow window kept.
pub const FLOW_WINDOW_MS: i64 = 5 * 60_000;

/// A stable 64-bit hash of a string (for dedup sets that only need equality).
pub fn hash_str(s: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}

#[derive(Debug, Clone, Default)]
pub struct CoinLife {
    pub first_ms: i64,
    pub last_ms: i64,
    pub trades: u64,
    pub buys: u64,
    pub sells: u64,
    pub last_price: f64,
    pub peak_price: f64,
    pub real_sol: f64,
    /// The most SOL the curve ever held (how far the coin got).
    pub peak_real_sol: f64,
    pub graduated: bool,
    /// (ms, price), one point per second at most, oldest first.
    pub prices: VecDeque<(i64, f64)>,
    /// Hashes of the buyers' addresses (8 bytes each instead of a 44 character string).
    buyers: HashSet<u64>,
    /// (ms, +sol for a buy, -sol for a sell) within the last `FLOW_WINDOW_MS`.
    flow: VecDeque<(i64, f64)>,
    /// Bumped on every accepted trade: the lifecycle loop evaluates a coin only when this moved.
    pub version: u64,
}

impl CoinLife {
    pub fn on_trade(&mut self, t: &Trade) {
        let ms = t.recv_ms;
        if self.trades == 0 || ms < self.first_ms {
            self.first_ms = ms;
        }
        self.last_ms = self.last_ms.max(ms);
        self.trades += 1;
        self.version += 1;
        if t.is_buy {
            self.buys += 1;
            if self.buyers.len() < MAX_BUYERS {
                self.buyers.insert(hash_str(&t.user));
            }
        } else {
            self.sells += 1;
        }
        let p = t.price();
        if p > 0.0 {
            self.last_price = p;
            self.peak_price = self.peak_price.max(p);
            match self.prices.back_mut() {
                Some(b) if ms - b.0 < 1000 => b.1 = p,
                _ => {
                    self.prices.push_back((ms, p));
                    if self.prices.len() > PRICE_POINTS {
                        self.prices.pop_front();
                    }
                }
            }
        }
        self.real_sol = t.real_sol;
        self.peak_real_sol = self.peak_real_sol.max(t.real_sol);
        if t.real_sol >= GRADUATION_REAL_SOL {
            self.graduated = true;
        }
        self.flow.push_back((ms, if t.is_buy { t.sol } else { -t.sol }));
        while self.flow.front().map_or(false, |f| self.last_ms - f.0 > FLOW_WINDOW_MS) {
            self.flow.pop_front();
        }
    }
    pub fn progress_pct(&self) -> f64 {
        self.real_sol / GRADUATION_REAL_SOL * 100.0
    }
    pub fn unique_buyers(&self) -> usize {
        self.buyers.len()
    }
    pub fn age_ms(&self, now: i64) -> i64 {
        now - self.first_ms
    }
    /// Net SOL flow (buys minus sells) in the last `secs` seconds (at most 5 minutes).
    pub fn net_flow(&self, now: i64, secs: u32) -> f64 {
        self.flow.iter().filter(|f| now - f.0 <= secs as i64 * 1000).map(|f| f.1).sum()
    }
    pub fn dead(&self, now: i64) -> bool {
        now - self.last_ms > DEAD_MS
    }
    pub fn evictable(&self, now: i64) -> bool {
        self.dead(now) || (self.graduated && now - self.last_ms > GRADUATED_LINGER_MS)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tr(user: &str, buy: bool, ms: i64, real: f64, sol: f64) -> Trade {
        let v_sol = 30.0 + real;
        Trade { mint: "M".into(), user: user.into(), is_buy: buy, sol, tokens: 1.0, slot: (ms / 400) as u64, signature: format!("s{ms}{user}"), recv_ms: ms, v_sol, v_tokens: 32190.0 / v_sol * 1e3, real_sol: real, ..Default::default() }
    }

    #[test]
    fn the_rolling_state_tracks_progress_peak_buyers_flow_and_age_and_stays_bounded() {
        let mut l = CoinLife::default();
        for i in 0..3000i64 {
            l.on_trade(&tr(&format!("w{}", i % 7000), i % 3 != 0, 1_000 + i * 250, (i as f64 / 40.0).min(60.0), 0.5));
        }
        assert_eq!(l.trades, 3000);
        assert!(l.prices.len() <= PRICE_POINTS);
        assert!((l.progress_pct() - 60.0 / 85.0 * 100.0).abs() < 1e-9);
        assert!(l.peak_price >= l.last_price);
        assert_eq!(l.unique_buyers(), 2000);
        // last 60 s: 240 trades, 2 of 3 buys -> 160*0.5 - 80*0.5
        let now = l.last_ms;
        assert!((l.net_flow(now, 60) - 40.0).abs() < 1.0);
        assert_eq!(l.age_ms(now), 2999 * 250);
        assert!(!l.evictable(now));
        assert!(l.evictable(now + DEAD_MS + 1));
        l.on_trade(&tr("g", true, now + 10, 85.0, 1.0));
        assert!(l.graduated && !l.evictable(now + 10) && l.evictable(now + 10 + GRADUATED_LINGER_MS + 1));
    }
}
