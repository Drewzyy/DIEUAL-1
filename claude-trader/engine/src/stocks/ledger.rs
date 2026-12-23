//! Stock paper executor: fees, slippage, partial fills, cash and T+1 settlement, position exits. Pure and deterministic.
//! Long only, regular hours only, flatten before the close (swing positions excepted). No order is ever sent anywhere.

use super::calendar::Calendar;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct FeeModel {
    /// SEC Section 31 fee, dollars per million dollars of sales (sells only). 20.60 from 2026-04-04. A setting: it changes with each appropriation.
    pub sec_per_million: f64,
    /// FINRA trading activity fee per share sold (sells only) and its cap per trade. A setting: a pause was proposed for late 2026.
    pub taf_per_share: f64,
    pub taf_cap: f64,
}

impl Default for FeeModel {
    fn default() -> Self {
        FeeModel { sec_per_million: 20.60, taf_per_share: 0.000195, taf_cap: 9.79 }
    }
}

fn round_up_cent(x: f64) -> f64 {
    if x <= 0.0 { 0.0 } else { ((x * 100.0 - 1e-9).ceil() / 100.0).max(0.01) }
}

impl FeeModel {
    /// Commission is always $0. Both regulatory fees round up to a cent (at least a cent).
    pub fn sell_fees(&self, shares: f64, notional: f64) -> f64 {
        if shares <= 0.0 {
            return 0.0;
        }
        let sec = round_up_cent(notional * self.sec_per_million / 1_000_000.0);
        let taf = round_up_cent((shares * self.taf_per_share).min(self.taf_cap));
        sec + taf
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct SlipModel {
    /// Pessimistic extra price move on every market order, in basis points, by kind of symbol.
    pub core_etf_bps: f64,
    pub large_bps: f64,
    pub other_bps: f64,
    /// A quote older than this many seconds is treated as a halt: nothing fills.
    pub stale_secs: i64,
    /// Share of the visible liquidity one order may take (1.0 = all of it).
    pub participation: f64,
    /// A spread wider than this many basis points blocks entries.
    pub max_spread_bps: f64,
}

impl Default for SlipModel {
    fn default() -> Self {
        SlipModel { core_etf_bps: 2.0, large_bps: 3.0, other_bps: 10.0, stale_secs: 15, participation: 0.10, max_spread_bps: 10.0 }
    }
}

pub const CORE_ETFS: [&str; 4] = ["SPY", "QQQ", "IWM", "DIA"];
pub const OTHER_ETFS: [&str; 4] = ["XLF", "XLK", "XLE", "SMH"];
pub const MEGA_CAPS: [&str; 12] = ["AAPL", "MSFT", "NVDA", "AMZN", "META", "GOOGL", "TSLA", "AMD", "AVGO", "NFLX", "JPM", "BAC"];

pub fn is_core(sym: &str) -> bool {
    CORE_ETFS.contains(&sym) || OTHER_ETFS.contains(&sym) || MEGA_CAPS.contains(&sym)
}

impl SlipModel {
    pub fn bps_for(&self, sym: &str) -> f64 {
        if CORE_ETFS.contains(&sym) {
            self.core_etf_bps
        } else if OTHER_ETFS.contains(&sym) || MEGA_CAPS.contains(&sym) {
            self.large_bps
        } else {
            self.other_bps
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct Quote {
    pub bid: f64,
    pub ask: f64,
    /// Sizes in shares (the feed's round lots multiplied out by the caller).
    pub bid_size: f64,
    pub ask_size: f64,
    pub ts: i64,
}

impl Quote {
    pub fn ok(&self) -> bool {
        self.bid > 0.0 && self.ask > 0.0 && self.ask >= self.bid
    }
    pub fn mid(&self) -> f64 {
        (self.bid + self.ask) / 2.0
    }
    pub fn spread_bps(&self) -> f64 {
        if self.ok() { (self.ask - self.bid) / self.mid() * 1e4 } else { f64::INFINITY }
    }
    pub fn stale(&self, now: i64, m: &SlipModel) -> bool {
        self.ts <= 0 || now - self.ts > m.stale_secs * 1000
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fill {
    pub shares: f64,
    pub price: f64,
}

/// Shares are counted in thousandths (Alpaca allows fractional shares of SPY and QQQ, also with extended hours limit orders).
pub const SHARE_STEP: f64 = 0.001;
/// No order smaller than this in dollars: the cent minimum on each regulatory fee would weigh too much.
pub const MIN_ORDER_USD: f64 = 50.0;

/// Round a share count down to the step.
pub fn round_shares(x: f64) -> f64 {
    if x.is_finite() && x > 0.0 { (x / SHARE_STEP + 1e-6).floor() / (1.0 / SHARE_STEP) } else { 0.0 }
}

/// Buy at the ask plus slippage, rounded up to the cent. Fractional shares. Takes at most `participation` of what is visible
/// (the quoted ask size, or a share of the last minute's volume if that is more). None when nothing can fill.
pub fn buy_fill(q: &Quote, want: f64, bps: f64, recent_minute_volume: f64, m: &SlipModel, now: i64) -> Option<Fill> {
    if !q.ok() || q.stale(now, m) {
        return None;
    }
    let price = (q.ask * (1.0 + bps / 1e4) * 100.0 - 1e-9).ceil() / 100.0;
    let visible = q.ask_size.max(recent_minute_volume * m.participation);
    let shares = round_shares(want.min(visible));
    if shares * price < MIN_ORDER_USD {
        return None;
    }
    Some(Fill { shares, price })
}

/// Sell at the bid minus slippage, rounded down to the cent. A sell takes the whole position unless the bid size is tiny.
pub fn sell_fill(q: &Quote, shares: f64, bps: f64, m: &SlipModel, now: i64) -> Option<Fill> {
    if !q.ok() || q.stale(now, m) || shares < SHARE_STEP / 2.0 {
        return None;
    }
    let price = (q.bid * (1.0 - bps / 1e4) * 100.0 + 1e-9).floor() / 100.0;
    if price <= 0.0 {
        return None;
    }
    Some(Fill { shares, price })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum AccountKind {
    /// Margin account used without leverage: sale proceeds can be used at once.
    #[default]
    Margin,
    /// Cash account: sale proceeds can be spent only after they settle (next trading day).
    Cash,
}

/// Cash and settlement. Buying power is settled cash (a margin account here is never used for leverage).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Cash {
    pub kind: AccountKind,
    cash: f64,
    unsettled: Vec<(i64, f64)>,
}

impl Cash {
    pub fn new(start: f64, kind: AccountKind) -> Cash {
        Cash { kind, cash: start, unsettled: vec![] }
    }
    pub fn settle(&mut self, now: i64) {
        let mut add = 0.0;
        self.unsettled.retain(|(t, a)| {
            if *t <= now {
                add += a;
                false
            } else {
                true
            }
        });
        self.cash += add;
    }
    pub fn buying_power(&self) -> f64 {
        self.cash
    }
    pub fn unsettled_total(&self) -> f64 {
        self.unsettled.iter().map(|(_, a)| a).sum()
    }
    /// Total cash including money still settling.
    pub fn total(&self) -> f64 {
        self.cash + self.unsettled_total()
    }
    pub fn debit(&mut self, amount: f64) -> bool {
        if amount > self.cash + 1e-9 {
            return false;
        }
        self.cash -= amount;
        true
    }
    pub fn credit(&mut self, amount: f64, now: i64, cal: &Calendar) {
        match self.kind {
            AccountKind::Margin => self.cash += amount,
            AccountKind::Cash => match cal.next_open_ms(now) {
                Some(t) => self.unsettled.push((t, amount)),
                None => self.cash += amount,
            },
        }
    }
}

/// How many shares (to a thousandth): the smaller of the size share of equity, the risk budget and what can be paid for.
pub fn size_shares(equity: f64, buying_power: f64, price: f64, stop: f64, size_pct: f64, risk_pct: f64) -> f64 {
    if price <= 0.0 {
        return 0.0;
    }
    let by_size = equity * size_pct / 100.0 / price;
    let risk_per_share = (price - stop).max(price * 0.001);
    let by_risk = equity * risk_pct / 100.0 / risk_per_share;
    let by_cash = buying_power / price;
    round_shares(by_size.min(by_risk).min(by_cash))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ExitReason {
    Stop,
    Target,
    Trail,
    Time,
    Flatten,
    Signal,
    Kill,
    Update,
}

impl ExitReason {
    pub fn text(&self) -> &'static str {
        match self {
            ExitReason::Stop => "stop",
            ExitReason::Target => "target",
            ExitReason::Trail => "trailing stop",
            ExitReason::Time => "time limit",
            ExitReason::Flatten => "flatten before close",
            ExitReason::Signal => "exit signal",
            ExitReason::Kill => "kill switch",
            ExitReason::Update => "app update",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Position {
    pub id: i64,
    pub lane: String,
    pub symbol: String,
    pub shares: f64,
    pub entry_ms: i64,
    pub entry_px: f64,
    pub stop: f64,
    pub target: Option<f64>,
    /// Trailing distance in dollars below the high water mark.
    pub trail: Option<f64>,
    pub high_water: f64,
    pub time_stop_ms: Option<i64>,
    /// Held across days (the swing lane): not flattened before the close.
    pub swing: bool,
    pub features: String,
    pub last_px: f64,
}

impl Position {
    pub fn unrealized(&self) -> f64 {
        (self.last_px - self.entry_px) * self.shares
    }

    /// Should this position be closed now, judged on the quote? A stale quote (a halt) never closes anything: the position waits
    /// and the exit fills at the first fresh price, not at the stop. Updates the high water mark and last price.
    pub fn check_exit(&mut self, q: &Quote, now: i64, cal: &Calendar, flatten_min: i64, m: &SlipModel) -> Option<ExitReason> {
        self.check_exit_with(q, now, cal, flatten_min, m, None)
    }

    /// Same as `check_exit`. `late` overrides the flatten decision when the caller applies its own deadline (extended hours positions).
    pub fn check_exit_with(&mut self, q: &Quote, now: i64, cal: &Calendar, flatten_min: i64, m: &SlipModel, late: Option<bool>) -> Option<ExitReason> {
        if q.stale(now, m) || !q.ok() {
            return None;
        }
        let px = q.bid;
        self.last_px = px;
        if px > self.high_water {
            self.high_water = px;
        }
        if !self.swing {
            let late = late.unwrap_or_else(|| match cal.minutes_to_close(now) {
                Some(mins) => mins <= flatten_min,
                None => true, // the market is not in its regular session: never carry an intraday position
            });
            if late {
                return Some(ExitReason::Flatten);
            }
        }
        if px <= self.stop {
            return Some(ExitReason::Stop);
        }
        if let Some(t) = self.target {
            if px >= t {
                return Some(ExitReason::Target);
            }
        }
        if let Some(d) = self.trail {
            if self.high_water > self.entry_px && px <= self.high_water - d {
                return Some(ExitReason::Trail);
            }
        }
        if let Some(t) = self.time_stop_ms {
            if now >= t {
                return Some(ExitReason::Time);
            }
        }
        None
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ClosedTrade {
    pub lane: String,
    pub symbol: String,
    pub shares: f64,
    pub entry_ms: i64,
    pub exit_ms: i64,
    pub entry_px: f64,
    pub exit_px: f64,
    pub fees: f64,
    pub pnl: f64,
    /// Net return on the money put in, a fraction.
    pub ret: f64,
    pub reason: String,
    /// Slippage charged on the buy and the sell together, in basis points. None on rows from before it was recorded.
    #[serde(default)]
    pub slip_bps: Option<f64>,
}

pub fn close_trade(p: &Position, fill: Fill, now: i64, reason: ExitReason, fees: &FeeModel) -> (ClosedTrade, f64) {
    let proceeds = fill.price * fill.shares;
    let f = fees.sell_fees(fill.shares, proceeds);
    let net = proceeds - f;
    let cost = p.entry_px * fill.shares;
    (
        ClosedTrade { lane: p.lane.clone(), symbol: p.symbol.clone(), shares: fill.shares, entry_ms: p.entry_ms, exit_ms: now, entry_px: p.entry_px, exit_px: fill.price, fees: f, pnl: net - cost, ret: if cost > 0.0 { (net - cost) / cost } else { 0.0 }, reason: reason.text().into(), slip_bps: None },
        net,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stocks::calendar::{utc_ms_for, CLOSE_MIN};

    fn q(bid: f64, ask: f64, ts: i64) -> Quote {
        Quote { bid, ask, bid_size: 500.0, ask_size: 500.0, ts }
    }
    // Wednesday 2026-12-16
    fn t(h: u16, m: u16) -> i64 {
        utc_ms_for((2026, 12, 16), h * 60 + m)
    }

    #[test]
    fn sec_and_taf_on_sells() {
        let f = FeeModel::default();
        // $10,000 sold: 10000 * 20.60 / 1e6 = 0.206 -> 0.21; 100 shares * 0.000195 = 0.0195 -> 0.02
        assert!((f.sell_fees(100.0, 10_000.0) - 0.23).abs() < 1e-9);
        // tiny sale: each fee is at least a cent
        assert!((f.sell_fees(1.0, 5.0) - 0.02).abs() < 1e-9);
        // the TAF cap: 100,000 shares would be 19.5, capped at 9.79
        let big = f.sell_fees(100_000.0, 1_000_000.0);
        assert!((big - (20.60 + 9.79)).abs() < 1e-9, "{big}");
        assert_eq!(f.sell_fees(0.0, 0.0), 0.0);
        let off = FeeModel { sec_per_million: 0.0, taf_per_share: 0.0, taf_cap: 0.0 };
        assert_eq!(off.sell_fees(10.0, 1000.0), 0.0);
    }

    #[test]
    fn fills_pay_the_spread_and_slippage() {
        let m = SlipModel::default();
        let now = t(10, 0);
        let b = buy_fill(&q(99.98, 100.02, now), 10.0, 3.0, 0.0, &m, now).unwrap();
        // 100.02 * 1.0003 = 100.050006 -> 100.06 (rounded up)
        assert_eq!((b.shares, b.price), (10.0, 100.06));
        let s = sell_fill(&q(99.98, 100.02, now), 10.0, 3.0, &m, now).unwrap();
        // 99.98 * 0.9997 = 99.950006 -> 99.95 (rounded down)
        assert_eq!(s.price, 99.95);
        assert_eq!(m.bps_for("SPY"), 2.0);
        assert_eq!(m.bps_for("AAPL"), 3.0);
        assert_eq!(m.bps_for("ZZZZ"), 10.0);
    }

    #[test]
    fn partial_fill_and_no_fill_on_a_halt() {
        let m = SlipModel::default();
        let now = t(10, 0);
        let mut quote = q(10.0, 10.02, now);
        quote.ask_size = 300.0;
        let f = buy_fill(&quote, 1000.0, 3.0, 0.0, &m, now).unwrap();
        assert_eq!(f.shares, 300.0); // only the visible 300 shares
        // a busy last minute shows more liquidity than the quote: 10% of 20,000 = 2000 shares
        let f = buy_fill(&quote, 1000.0, 3.0, 20_000.0, &m, now).unwrap();
        assert_eq!(f.shares, 1000.0);
        // stale quote: nothing fills (halt)
        assert!(buy_fill(&q(10.0, 10.02, now - 20_000), 10.0, 3.0, 0.0, &m, now).is_none());
        assert!(sell_fill(&q(10.0, 10.02, now - 20_000), 10.0, 3.0, &m, now).is_none());
        // crossed or empty quote
        assert!(buy_fill(&q(10.1, 10.0, now), 10.0, 3.0, 0.0, &m, now).is_none());
        assert!(buy_fill(&q(0.0, 0.0, now), 10.0, 3.0, 0.0, &m, now).is_none());
    }

    #[test]
    fn spread_in_basis_points() {
        let x = q(99.95, 100.05, 1);
        assert!((x.spread_bps() - 10.0).abs() < 0.01);
        assert!(q(0.0, 1.0, 1).spread_bps().is_infinite() || q(0.0, 1.0, 1).spread_bps() > 0.0);
    }

    #[test]
    fn t_plus_one_in_a_cash_account_only() {
        let cal = Calendar::default();
        let now = t(11, 0);
        let mut margin = Cash::new(1000.0, AccountKind::Margin);
        assert!(margin.debit(1000.0));
        margin.credit(1100.0, now, &cal);
        assert_eq!(margin.buying_power(), 1100.0);

        let mut cash = Cash::new(1000.0, AccountKind::Cash);
        assert!(cash.debit(1000.0));
        assert!(!cash.debit(1.0), "no money left to spend");
        cash.credit(1100.0, now, &cal);
        assert_eq!(cash.buying_power(), 0.0, "proceeds are unsettled until the next trading day");
        assert_eq!(cash.total(), 1100.0);
        cash.settle(t(15, 0));
        assert_eq!(cash.buying_power(), 0.0);
        cash.settle(utc_ms_for((2026, 12, 17), 9 * 60 + 30));
        assert_eq!(cash.buying_power(), 1100.0);
    }

    #[test]
    fn sizing_uses_the_smallest_limit() {
        // equity 10,000, 10% size = 1000 / 50 = 20 shares; risk 0.5% = 50 / 1 per share = 50; cash 10,000
        assert_eq!(size_shares(10_000.0, 10_000.0, 50.0, 49.0, 10.0, 0.5), 20.0);
        // a wide stop of $5: risk allows only 10 shares
        assert_eq!(size_shares(10_000.0, 10_000.0, 50.0, 45.0, 10.0, 0.5), 10.0);
        // little cash
        assert_eq!(size_shares(10_000.0, 120.0, 50.0, 49.0, 10.0, 0.5), 2.4);
        assert_eq!(size_shares(10_000.0, 120.0, 0.0, 49.0, 10.0, 0.5), 0.0);
    }

    #[test]
    fn fractional_shares_round_down_and_tiny_orders_are_refused() {
        let m = SlipModel::default();
        let now = t(10, 0);
        assert_eq!(round_shares(1.36999999), 1.369);
        assert_eq!(round_shares(0.3), 0.3);
        assert_eq!(round_shares(-1.0), 0.0);
        let want = size_shares(10_000.0, 10_000.0, 700.0, 695.0, 10.0, 0.5);
        assert_eq!(want, 1.428);
        let b = buy_fill(&q(699.98, 700.02, now), want, 2.0, 0.0, &m, now).unwrap();
        assert_eq!(b.shares, 1.428);
        // half a share can be sold again
        assert_eq!(sell_fill(&q(699.98, 700.02, now), 0.5, 2.0, &m, now).unwrap().shares, 0.5);
        assert!(buy_fill(&q(699.98, 700.02, now), 0.05, 2.0, 0.0, &m, now).is_none(), "35 dollars is under the minimum order");
        assert!(buy_fill(&q(699.98, 700.02, now), 0.0, 2.0, 0.0, &m, now).is_none());
    }

    fn pos() -> Position {
        Position { id: 1, lane: "orb5".into(), symbol: "AAPL".into(), shares: 10.0, entry_ms: t(10, 0), entry_px: 100.0, stop: 99.0, target: Some(102.0), trail: None, high_water: 100.0, time_stop_ms: None, swing: false, features: String::new(), last_px: 100.0 }
    }

    #[test]
    fn exits_stop_target_trail_time() {
        let cal = Calendar::default();
        let m = SlipModel::default();
        let now = t(11, 0);
        let mut p = pos();
        assert_eq!(p.check_exit(&q(100.4, 100.5, now), now, &cal, 5, &m), None);
        assert_eq!(p.check_exit(&q(98.9, 99.0, now), now, &cal, 5, &m), Some(ExitReason::Stop));
        let mut p = pos();
        assert_eq!(p.check_exit(&q(102.1, 102.2, now), now, &cal, 5, &m), Some(ExitReason::Target));
        let mut p = pos();
        p.target = None;
        p.trail = Some(1.0);
        assert_eq!(p.check_exit(&q(101.5, 101.6, now), now, &cal, 5, &m), None);
        assert_eq!(p.high_water, 101.5);
        assert_eq!(p.check_exit(&q(100.4, 100.5, now), now, &cal, 5, &m), Some(ExitReason::Trail));
        let mut p = pos();
        p.time_stop_ms = Some(now - 1);
        assert_eq!(p.check_exit(&q(100.1, 100.2, now), now, &cal, 5, &m), Some(ExitReason::Time));
    }

    #[test]
    fn a_halt_does_not_trigger_the_stop_and_the_exit_fills_at_the_first_fresh_price() {
        let cal = Calendar::default();
        let m = SlipModel::default();
        let now = t(11, 0);
        let mut p = pos();
        // quote is 5 minutes old: no exit decision, even though it is below the stop
        assert_eq!(p.check_exit(&q(90.0, 90.1, now - 300_000), now, &cal, 5, &m), None);
        // reopens far below the stop: the exit fills at that price, not at 99.00
        let fresh = q(94.0, 94.1, now + 1000);
        assert_eq!(p.check_exit(&fresh, now + 1000, &cal, 5, &m), Some(ExitReason::Stop));
        let fill = sell_fill(&fresh, p.shares, 3.0, &m, now + 1000).unwrap();
        assert!(fill.price < 94.0 && fill.price < p.stop);
    }

    #[test]
    fn intraday_positions_are_flattened_before_the_close_swing_positions_are_not() {
        let cal = Calendar::default();
        let m = SlipModel::default();
        let now = utc_ms_for((2026, 12, 16), CLOSE_MIN - 5);
        let mut p = pos();
        assert_eq!(p.check_exit(&q(100.4, 100.5, now), now, &cal, 5, &m), Some(ExitReason::Flatten));
        let mut p = pos();
        p.swing = true;
        assert_eq!(p.check_exit(&q(100.4, 100.5, now), now, &cal, 5, &m), None);
        // 6 minutes before: still holding
        let early = utc_ms_for((2026, 12, 16), CLOSE_MIN - 6);
        let mut p = pos();
        assert_eq!(p.check_exit(&q(100.4, 100.5, early), early, &cal, 5, &m), None);
        // after hours an intraday position is closed too
        let late = utc_ms_for((2026, 12, 16), CLOSE_MIN + 10);
        let mut p = pos();
        assert_eq!(p.check_exit(&q(100.4, 100.5, late), late, &cal, 5, &m), Some(ExitReason::Flatten));
    }

    #[test]
    fn closing_a_trade_counts_fees() {
        let p = pos();
        let (c, net) = close_trade(&p, Fill { shares: 10.0, price: 102.0 }, t(12, 0), ExitReason::Target, &FeeModel::default());
        // proceeds 1020: SEC 0.0210 -> 0.03, TAF 0.00195 -> 0.01
        assert!((c.fees - 0.04).abs() < 1e-9, "{}", c.fees);
        assert!((net - 1019.96).abs() < 1e-9);
        assert!((c.pnl - 19.96).abs() < 1e-9);
        assert!((c.ret - 0.01996).abs() < 1e-9);
    }
}
