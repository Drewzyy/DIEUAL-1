//! Extended hours paper trading (pre-market 4:00 to 9:30 and after hours 16:00 to 20:00 New York time) for the focus symbols.
//! Pure rules only, no network: which session it is, the quote gate, limit-only fills with pessimistic costs, the flatten deadlines
//! and the lanes that make sense outside the regular session. Nothing here sends an order anywhere. PAPER ONLY.
//!
//! Real extended hours orders (Alpaca) must be limit orders with the extended hours flag and a day time in force; the paper
//! executor behaves the same way: it only fills when a limit is marketable against a fresh quote, on wider costs than the day session.

use super::calendar::{self, Calendar, Session};
use super::indicators::Bar;
use super::lanes::Signal;
use super::ledger::{round_shares, Fill, Position, Quote, SlipModel, MIN_ORDER_USD, SHARE_STEP};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct ExtendedHours {
    /// Master switch. Paper only: it changes nothing about real money, which stays locked.
    pub enabled: bool,
    /// Trade the pre-market session (4:00 to 9:30 ET).
    pub pre: bool,
    /// Trade the after-hours session (16:00 to 20:00 ET, or 13:00 to 17:00 after an early close).
    pub post: bool,
    /// Position size and risk multiplier against the regular session (0.5 = half size).
    pub size_mult: f64,
    /// Entries are blocked when the quoted spread is wider than this many percent of the price. 0.05 means 0.05%, which is 5 basis points.
    pub max_spread_pct: f64,
    /// No quote for this many seconds means no trade (the free feed is thin outside regular hours).
    pub quote_stale_secs: i64,
    /// Slippage multiplier on the regular session numbers. Extended hours books are thin, so it is pessimistic.
    pub slip_mult: f64,
    /// How far through the quote the simulated limit price is placed, in basis points. A fill whose slippage goes past it does not happen.
    pub limit_buffer_bps: f64,
    /// Share of the quoted size one order may take (the regular session uses the whole visible size and a share of the last minute).
    pub participation_mult: f64,
    /// Hold day positions opened in the regular session into after hours (default off: they flatten before 16:00).
    pub hold_into_after_hours: bool,
    /// A pre-market position that is still open at 9:30 becomes a regular session position (default off: it flattens before 9:30).
    pub convert_pre_to_regular: bool,
    /// Lane numbers, starting values and not measured.
    pub earn_min_score: f64,
    pub earn_max_age_min: f64,
    pub drift_min_move_pct: f64,
    pub gap_min_pct: f64,
    pub mom_min_rvol: f64,
}

impl Default for ExtendedHours {
    fn default() -> Self {
        ExtendedHours {
            enabled: true,
            pre: true,
            post: true,
            size_mult: 0.5,
            max_spread_pct: 0.05,
            quote_stale_secs: 30,
            slip_mult: 2.5,
            limit_buffer_bps: 8.0,
            participation_mult: 0.5,
            hold_into_after_hours: false,
            convert_pre_to_regular: false,
            earn_min_score: 2.0,
            earn_max_age_min: 45.0,
            drift_min_move_pct: 0.15,
            gap_min_pct: 0.3,
            mom_min_rvol: 1.5,
        }
    }
}

impl ExtendedHours {
    /// Is trading allowed in this session (Pre or After)? Regular and Closed are never extended sessions.
    pub fn allows(&self, s: Session) -> bool {
        self.enabled && match s {
            Session::Pre => self.pre,
            Session::After => self.post,
            _ => false,
        }
    }
    pub fn pre_on(&self) -> bool {
        self.enabled && self.pre
    }
    pub fn post_on(&self) -> bool {
        self.enabled && self.post
    }
}

/// The session the paper engine may open new extended positions in right now, if any.
pub fn trading_session(cal: &Calendar, e: &ExtendedHours, now: i64) -> Option<Session> {
    let s = cal.session_at(now);
    if e.allows(s) { Some(s) } else { None }
}

/// The label the app shows for a session: Pre-market, Open, After hours or Closed.
pub fn label(s: Session) -> &'static str {
    match s {
        Session::Pre => "Pre-market",
        Session::Regular => "Open",
        Session::After => "After hours",
        Session::Closed => "Closed",
    }
}

// ---------------------------------------------------------------------------------------------- quote gate and fills

/// Why an extended hours entry is refused on this quote, or None when it may go ahead.
pub fn entry_block(q: &Quote, now: i64, e: &ExtendedHours) -> Option<&'static str> {
    if !q.ok() {
        return Some("no usable quote");
    }
    if q.ts <= 0 || now - q.ts > e.quote_stale_secs * 1000 {
        return Some("quote is stale");
    }
    let spread_pct = q.spread_bps() / 100.0;
    if spread_pct > e.max_spread_pct {
        return Some("spread is too wide");
    }
    None
}

/// Limit buy: the limit sits `limit_buffer_bps` above the ask. The fill price is the ask plus slippage (the regular numbers times
/// `slip_mult`), rounded up to the cent. It happens only when that price is at or under the limit and the quote is fresh. The size is a
/// share of the quoted ask size only: no minute volume boost. None when nothing fills.
pub fn ext_buy_fill(q: &Quote, want: f64, bps: f64, now: i64, e: &ExtendedHours) -> Option<Fill> {
    if !q.ok() || q.ts <= 0 || now - q.ts > e.quote_stale_secs * 1000 {
        return None;
    }
    let limit = round_down_cent(q.ask * (1.0 + e.limit_buffer_bps / 1e4));
    let price = (q.ask * (1.0 + bps * e.slip_mult / 1e4) * 100.0 - 1e-9).ceil() / 100.0;
    if price > limit + 1e-9 {
        return None; // the limit is not marketable at the price this book would really give
    }
    let visible = (q.ask_size * e.participation_mult).floor();
    let shares = round_shares(want.min(visible));
    if shares * price < MIN_ORDER_USD {
        return None;
    }
    Some(Fill { shares, price })
}

/// Limit sell: the limit sits `limit_buffer_bps` under the bid. All or nothing: the position sells whole when the quoted bid size (times
/// the participation share) can take it, otherwise it waits for the next quote. The fill price is the bid minus slippage, rounded down.
pub fn ext_sell_fill(q: &Quote, shares: f64, bps: f64, now: i64, e: &ExtendedHours) -> Option<Fill> {
    if !q.ok() || q.ts <= 0 || now - q.ts > e.quote_stale_secs * 1000 || shares < SHARE_STEP / 2.0 {
        return None;
    }
    let limit = round_up_cent(q.bid * (1.0 - e.limit_buffer_bps / 1e4));
    let price = (q.bid * (1.0 - bps * e.slip_mult / 1e4) * 100.0 + 1e-9).floor() / 100.0;
    if price <= 0.0 || price < limit - 1e-9 {
        return None;
    }
    if (q.bid_size * e.participation_mult).floor() < shares {
        return None;
    }
    Some(Fill { shares, price })
}

fn round_down_cent(x: f64) -> f64 {
    (x * 100.0 + 1e-9).floor() / 100.0
}
fn round_up_cent(x: f64) -> f64 {
    (x * 100.0 - 1e-9).ceil() / 100.0
}

// ---------------------------------------------------------------------------------------------- flatten rules

/// Where a position was opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Home {
    Regular,
    Pre,
    Post,
}

pub fn home_of(cal: &Calendar, entry_ms: i64) -> Home {
    match cal.session_at(entry_ms) {
        Session::Pre => Home::Pre,
        Session::After => Home::Post,
        _ => Home::Regular,
    }
}

/// When must this intraday position be out? (deadline, session end), both UTC ms. None for days with no market.
/// Regular position: `flatten_min` before the close, or before the end of after hours when "hold into after hours" is on.
/// Post position: before the end of after hours (19:55 by default). Pre position: before 9:30, or the regular rule when it may convert.
/// With extended hours off every position gets the regular rule, as before.
pub fn deadline(cal: &Calendar, e: &ExtendedHours, home: Home, entry_ms: i64, flatten_min: i64) -> Option<(i64, i64)> {
    let et = calendar::to_et(entry_ms);
    let (o, c) = cal.hours(et.date)?;
    let at = |m: u16| calendar::utc_ms_for(et.date, m);
    let regular = || if e.hold_into_after_hours && e.post_on() { at(calendar::after_end_min(c)) } else { at(c) };
    let end = match home {
        Home::Regular => regular(),
        Home::Post => at(calendar::after_end_min(c)),
        Home::Pre => if e.convert_pre_to_regular { regular() } else { at(o) },
    };
    Some((end - flatten_min * 60_000, end))
}

/// True when a position follows an extended rule (not the plain regular session one).
pub fn extended_path(cal: &Calendar, e: &ExtendedHours, p: &Position) -> bool {
    match home_of(cal, p.entry_ms) {
        Home::Regular => e.hold_into_after_hours && e.post_on(),
        _ => true,
    }
}

/// How many minutes before the end of the current extended session a new entry is still allowed (flatten time plus one minute).
pub fn minutes_left(cal: &Calendar, now: i64) -> Option<i64> {
    let et = calendar::to_et(now);
    let (o, c) = cal.hours(et.date)?;
    let end = match cal.session_at(now) {
        Session::Pre => o,
        Session::After => calendar::after_end_min(c),
        _ => return None,
    };
    Some((calendar::utc_ms_for(et.date, end) - now) / 60_000)
}

// ---------------------------------------------------------------------------------------------- lanes

/// What the lane evaluation sees of one symbol in an extended session. Built only from extended session bars: the VWAP starts at
/// 16:00 after the close and at 4:00 pre-market. Missing numbers are None and make the lane skip.
#[derive(Debug, Clone, Default)]
pub struct XSnap {
    pub symbol: String,
    pub post: bool,
    pub minute: u16,
    pub price: f64,
    pub spread_bps: f64,
    pub bar: Bar,
    pub bars_n: usize,
    pub vwap: Option<f64>,
    pub vwap_sd: Option<f64>,
    pub rsi2: Option<f64>,
    pub atr: Option<f64>,
    /// The reference close: the regular close after hours, the previous day's close pre-market.
    pub ref_close: f64,
    pub move_pct: Option<f64>,
    pub rvol: Option<f64>,
    pub high_prior: Option<f64>,
    pub recent_low: Option<f64>,
    pub above_sma200: Option<bool>,
    /// Sum of fresh mega-cap earnings headline scores and the age in minutes of the newest one.
    pub earn_score: f64,
    pub earn_age_min: f64,
    pub minutes_left: i64,
}

pub const AH_DRIFT: &str = "ah-earnings-drift";
pub const PM_GAP: &str = "pm-gap-continuation";

pub const AH_DRIFT_EVIDENCE: &str = "After earnings drift: after a big company reports, its stock tends to keep moving the same way for days (Bernard and Thomas 1989, written from memory and not rechecked, UNVERIFIED). That research is about single stocks over days, not index ETFs over minutes, and after hours spreads are wide. This lane buys SPY or QQQ when a mega cap earnings headline is good and the ETF holds above its 16:00 close and its after hours VWAP. Evidence: weak and untested here.";
pub const PM_GAP_EVIDENCE: &str = "Pre-market gap continuation: the idea that a gap which holds above pre-market VWAP keeps going into the open is trader practice. Overnight return research exists (Lou, Polk, Skouras 2019, written from memory and not rechecked, UNVERIFIED) but says nothing about a rule on thin pre-market volume. Gaps often fade at the open. Evidence: weak and untested here.";

/// Plain reason a lane does not run in this extended session, or None when it runs.
pub fn skip_reason(lane: &str, post: bool) -> Option<&'static str> {
    match lane {
        "orb5" | "orb15" => Some("Opening range breakouts need the 9:30 open and its range, so they do not run in extended hours."),
        "vwap-pullback" => Some("It needs the regular session trend and moving averages, which are not reliable on thin extended hours volume."),
        "gap-and-go" => Some("Gap and go is built on the 9:30 open. Pre-market gaps are handled by the pre-market gap continuation lane."),
        "spy-last-half" => Some("It buys in the last half hour of the regular session only."),
        "news-momentum" => Some("Single headline momentum is skipped for index ETFs. Earnings reactions are handled by the after hours earnings drift lane."),
        "rsi2-daily" => Some("The daily swing lane buys only in the last minutes of the regular session. It is the one lane that may hold overnight."),
        AH_DRIFT if !post => Some("After hours earnings drift runs only after the close."),
        PM_GAP if post => Some("Pre-market gap continuation runs only before the open."),
        "vwap-reversion" | "rvol-momentum" | AH_DRIFT | PM_GAP => None,
        _ => Some("Unknown lane."),
    }
}

fn mk(lane: &str, x: &XSnap, stop: f64, target: Option<f64>, trail: Option<f64>, limit: Option<i64>, why: String) -> Option<Signal> {
    let stop = if stop >= x.price * 0.999 { x.price * 0.998 } else { stop };
    if x.price <= 0.0 || stop <= 0.0 {
        return None;
    }
    Some(Signal { lane: lane.into(), symbol: x.symbol.clone(), stop, target, trail, time_limit_min: limit, swing: false, why })
}

/// Run one lane on an extended session snapshot. Lanes with a skip reason return None. Long only.
pub fn evaluate(lane: &str, x: &XSnap, e: &ExtendedHours) -> Option<Signal> {
    if skip_reason(lane, x.post).is_some() || x.price <= 0.0 || x.bars_n < 5 {
        return None;
    }
    let atr = x.atr.unwrap_or(x.price * 0.0015);
    match lane {
        "vwap-reversion" => {
            let (vwap, sd, rsi) = (x.vwap?, x.vwap_sd?, x.rsi2?);
            if x.bars_n < 20 || sd <= 0.0 || x.rvol.map(|r| r >= 3.0).unwrap_or(false) {
                return None;
            }
            if !(x.bar.c <= vwap - 2.0 * sd && rsi < 10.0 && x.bar.c > x.bar.o) || x.above_sma200 == Some(false) || vwap < x.price * 1.001 {
                return None;
            }
            let stop = x.recent_low.unwrap_or(x.bar.l).min(x.bar.l) - 0.5 * sd;
            mk(lane, x, stop, Some(vwap), None, Some(20), format!("extended hours: {:.1} deviations under the session VWAP with RSI(2) {rsi:.0} and the first up bar", (vwap - x.bar.c) / sd))
        }
        "rvol-momentum" => {
            let (rv, vwap, hod) = (x.rvol?, x.vwap?, x.high_prior?);
            if rv < e.mom_min_rvol || !(x.bar.c > hod && x.price > vwap) {
                return None;
            }
            mk(lane, x, x.price - 1.5 * atr, None, Some(atr), Some(30), format!("extended hours: new session high {hod:.2} on relative volume {rv:.1}"))
        }
        AH_DRIFT => {
            let (vwap, mv) = (x.vwap?, x.move_pct?);
            if x.earn_score < e.earn_min_score || x.earn_age_min > e.earn_max_age_min || mv < e.drift_min_move_pct || x.price <= vwap {
                return None;
            }
            if x.rvol.map(|r| r < 1.0).unwrap_or(false) {
                return None;
            }
            mk(lane, x, x.price - 1.5 * atr, Some(x.price + 2.0 * atr), None, Some(45), format!("mega cap earnings score {:.1}, {:.0} minutes old, up {mv:.2}% from the 16:00 close and above the after hours VWAP", x.earn_score, x.earn_age_min))
        }
        PM_GAP => {
            let (vwap, mv, hod) = (x.vwap?, x.move_pct?, x.high_prior?);
            if !(480..=555).contains(&x.minute) || mv < e.gap_min_pct || x.price <= vwap || !(x.bar.c > hod) {
                return None;
            }
            if x.rvol.map(|r| r < 1.2).unwrap_or(false) {
                return None;
            }
            let stop = if vwap < x.price * 0.998 { vwap } else { x.price * 0.997 };
            let risk = x.price - stop;
            mk(lane, x, stop, Some(x.price + 2.0 * risk), None, Some(30), format!("gapped up {mv:.2}% and broke the pre-market high {hod:.2} while above the pre-market VWAP"))
        }
        _ => None,
    }
}

/// The note shown with a lane in the app.
pub fn lane_note(lane: &str) -> String {
    match (skip_reason(lane, true), skip_reason(lane, false)) {
        (None, None) => "Runs in pre-market and after hours.".into(),
        (None, Some(_)) => "Runs after hours only.".into(),
        (Some(_), None) => "Runs pre-market only.".into(),
        (Some(r), Some(_)) => format!("Skipped in extended hours: {r}"),
    }
}

/// Settings checks, in plain words.
pub fn validate(e: &ExtendedHours) -> Result<(), String> {
    let chk = |ok: bool, m: &str| if ok { Ok(()) } else { Err(m.to_string()) };
    chk((0.1..=1.0).contains(&e.size_mult), "Extended hours size must be between 0.1 and 1 times the normal size.")?;
    chk((0.005..=1.0).contains(&e.max_spread_pct), "The extended hours spread limit must be between 0.005 and 1 percent.")?;
    chk((5..=300).contains(&e.quote_stale_secs), "Extended hours quotes must be fresher than 5 to 300 seconds.")?;
    chk((1.0..=10.0).contains(&e.slip_mult), "The extended hours slippage multiplier must be between 1 and 10.")?;
    chk((1.0..=50.0).contains(&e.limit_buffer_bps), "The limit price buffer must be between 1 and 50 basis points.")?;
    chk(e.participation_mult > 0.0 && e.participation_mult <= 1.0, "The extended hours share of quoted size must be above 0 and at most 1.")?;
    Ok(())
}

/// Used by the view and the runtime: is the engine allowed to trade in the session at `now`?
pub fn active_now(cal: &Calendar, e: &ExtendedHours, now: i64) -> bool {
    trading_session(cal, e, now).is_some()
}

/// Settings tests and the quote slip helper: the pessimistic slip for a symbol in basis points.
pub fn slip_bps(m: &SlipModel, sym: &str, e: &ExtendedHours) -> f64 {
    m.bps_for(sym) * e.slip_mult
}

#[cfg(test)]
mod tests {
    use super::*;
    use calendar::{days_from_civil, utc_ms_for};

    fn ny(y: i32, m: u32, d: u32, h: u32, min: u32) -> i64 {
        utc_ms_for((y, m, d), (h * 60 + min) as u16)
    }
    fn q(bid: f64, ask: f64, bs: f64, as_: f64, ts: i64) -> Quote {
        Quote { bid, ask, bid_size: bs, ask_size: as_, ts }
    }
    fn on() -> ExtendedHours {
        ExtendedHours::default()
    }
    fn pos(entry: i64) -> Position {
        Position { id: 1, lane: "rvol-momentum".into(), symbol: "SPY".into(), shares: 2.0, entry_ms: entry, entry_px: 500.0, stop: 499.0, target: None, trail: None, high_water: 500.0, time_stop_ms: None, swing: false, features: String::new(), last_px: 500.0 }
    }

    #[test]
    fn sessions_with_dst_and_early_close() {
        let c = Calendar::default();
        // Fri 2026-10-30 is still daylight time (UTC-4), Mon 2026-11-02 is standard time (UTC-5): New York wall times stay the same.
        for (y, m, d) in [(2026, 10, 30), (2026, 11, 2)] {
            assert_eq!(c.session_at(ny(y, m, d, 3, 59)), Session::Closed);
            assert_eq!(c.session_at(ny(y, m, d, 4, 0)), Session::Pre);
            assert_eq!(c.session_at(ny(y, m, d, 16, 0)), Session::After);
            assert_eq!(c.session_at(ny(y, m, d, 19, 59)), Session::After);
            assert_eq!(c.session_at(ny(y, m, d, 20, 0)), Session::Closed);
        }
        // the clock hour in UTC differs by one hour across the change
        assert_eq!(ny(2026, 10, 30, 16, 0), days_from_civil(2026, 10, 30) * 86_400_000 + 20 * 3_600_000);
        assert_eq!(ny(2026, 11, 2, 16, 0), days_from_civil(2026, 11, 2) * 86_400_000 + 21 * 3_600_000);
        // early close Thursday 2026-12-24: regular to 13:00, after hours 13:00 to 17:00
        assert_eq!(c.session_at(ny(2026, 12, 24, 12, 59)), Session::Regular);
        assert_eq!(c.session_at(ny(2026, 12, 24, 13, 0)), Session::After);
        assert_eq!(c.session_at(ny(2026, 12, 24, 16, 59)), Session::After);
        assert_eq!(c.session_at(ny(2026, 12, 24, 17, 0)), Session::Closed);
        // weekends and holidays have no sessions
        assert_eq!(c.session_at(ny(2026, 12, 19, 10, 0)), Session::Closed);
        assert_eq!(c.session_at(ny(2026, 12, 25, 17, 0)), Session::Closed);
        assert_eq!(calendar::after_end_min(calendar::EARLY_CLOSE_MIN), 17 * 60);
    }

    #[test]
    fn the_broker_calendar_early_close_moves_after_hours_too() {
        let json = r#"[{"date":"2026-12-17","open":"09:30","close":"13:00"}]"#;
        let c = Calendar::from_json(json, (2026, 12, 17), (2026, 12, 17)).unwrap();
        assert_eq!(c.session_at(ny(2026, 12, 17, 14, 0)), Session::After);
        assert_eq!(c.session_at(ny(2026, 12, 17, 17, 0)), Session::Closed);
    }

    #[test]
    fn session_switches_decide_what_trades() {
        let c = Calendar::default();
        let e = on();
        assert_eq!(trading_session(&c, &e, ny(2026, 12, 16, 8, 0)), Some(Session::Pre));
        assert_eq!(trading_session(&c, &e, ny(2026, 12, 16, 11, 0)), None, "regular hours are not an extended session");
        assert_eq!(trading_session(&c, &e, ny(2026, 12, 16, 17, 0)), Some(Session::After));
        assert_eq!(trading_session(&c, &e, ny(2026, 12, 16, 21, 0)), None);
        let no_post = ExtendedHours { post: false, ..on() };
        assert_eq!(trading_session(&c, &no_post, ny(2026, 12, 16, 17, 0)), None);
        assert_eq!(trading_session(&c, &no_post, ny(2026, 12, 16, 8, 0)), Some(Session::Pre));
        let off = ExtendedHours { enabled: false, ..on() };
        assert!(!active_now(&c, &off, ny(2026, 12, 16, 17, 0)));
        assert_eq!(label(Session::Pre), "Pre-market");
        assert_eq!(label(Session::After), "After hours");
    }

    #[test]
    fn websocket_window_extends_only_when_extended_hours_are_on() {
        let mut c = Calendar::default();
        let t = |h, m| ny(2026, 12, 16, h, m);
        assert!(!c.wants_connection(t(3, 30)) && !c.wants_connection(t(8, 0)) && c.wants_connection(t(9, 5)));
        assert!(!c.wants_connection(t(16, 30)));
        c.set_extended(true, true);
        assert!(!c.wants_connection(t(3, 30)), "still closed overnight");
        assert!(c.wants_connection(t(3, 55)) && c.wants_connection(t(4, 0)) && c.wants_connection(t(8, 0)));
        assert!(c.wants_connection(t(19, 59)) && !c.wants_connection(t(20, 0)) && !c.wants_connection(t(20, 11)));
        assert!(!c.wants_connection(ny(2026, 12, 19, 10, 0)), "closed on weekends");
        // early close: the window ends at 17:00
        assert!(c.wants_connection(ny(2026, 12, 24, 16, 59)) && !c.wants_connection(ny(2026, 12, 24, 17, 11)));
        // only after hours on: the morning window is the old one
        c.set_extended(false, true);
        assert!(!c.wants_connection(t(8, 0)) && c.wants_connection(t(18, 0)));
    }

    #[test]
    fn time_travel_waits_through_extended_sessions_and_runs_when_fully_closed() {
        use super::super::replay::{should_run, Gate};
        let g = Gate { enabled: true, stocks_on: true, killed: false, on_battery: Some(false), pause_on_battery: true, busy: false };
        let mut c = Calendar::default();
        c.set_extended(true, true);
        let t = |h, m| ny(2026, 12, 16, h, m);
        assert!(should_run(&g, &c, t(18, 0)).is_err(), "after hours is a live session");
        assert!(should_run(&g, &c, t(8, 0)).is_err(), "pre-market is a live session");
        assert!(should_run(&g, &c, t(21, 0)).is_ok());
        assert!(should_run(&g, &c, t(2, 0)).is_ok());
        assert!(should_run(&g, &c, ny(2026, 12, 19, 12, 0)).is_ok(), "weekends are fully closed");
        c.set_extended(false, false);
        assert!(should_run(&g, &c, t(18, 0)).is_ok(), "with extended hours off the old behavior stays");
    }

    #[test]
    fn spread_gate_uses_percent_of_price() {
        let now = 1_000_000;
        let e = on(); // 0.05% = 5 bps
        assert_eq!(entry_block(&q(500.00, 500.20, 100.0, 100.0, now), now, &e), None, "4 bps passes");
        assert_eq!(entry_block(&q(500.00, 500.30, 100.0, 100.0, now), now, &e), Some("spread is too wide"), "6 bps blocks");
        let loose = ExtendedHours { max_spread_pct: 0.10, ..on() };
        assert_eq!(entry_block(&q(500.00, 500.30, 100.0, 100.0, now), now, &loose), None);
        assert_eq!(entry_block(&q(0.0, 500.0, 1.0, 1.0, now), now, &e), Some("no usable quote"));
    }

    #[test]
    fn stale_quotes_never_trade() {
        let e = on(); // 30 seconds
        let now = 1_000_000;
        assert!(entry_block(&q(500.0, 500.1, 100.0, 100.0, now - 31_000), now, &e).is_some());
        assert!(ext_buy_fill(&q(500.0, 500.1, 100.0, 100.0, now - 31_000), 2.0, 2.0, now, &e).is_none());
        assert!(ext_sell_fill(&q(500.0, 500.1, 100.0, 100.0, now - 31_000), 2.0, 2.0, now, &e).is_none());
        assert!(ext_buy_fill(&q(500.0, 500.1, 100.0, 100.0, now - 29_000), 2.0, 2.0, now, &e).is_some());
        assert!(ext_buy_fill(&q(500.0, 500.1, 100.0, 100.0, 0), 2.0, 2.0, now, &e).is_none(), "no timestamp means no quote");
    }

    #[test]
    fn limit_buys_fill_only_when_marketable_with_pessimistic_slippage_and_partials() {
        let e = on();
        let now = 1_000_000;
        let quote = q(500.00, 500.10, 100.0, 100.0, now);
        // SPY slips 2 bps, times 2.5 = 5 bps: 500.10 * 1.0005 = 500.35 (rounded up to 500.36), under the limit of 500.10 * 1.0008 = 500.50
        let f = ext_buy_fill(&quote, 2.0, 2.0, now, &e).unwrap();
        assert_eq!((f.shares, f.price), (2.0, 500.36));
        // a thin name slips 10 bps times 2.5 = 25 bps, past the 8 bps limit: no fill
        assert!(ext_buy_fill(&quote, 2.0, 10.0, now, &e).is_none());
        // partial: only half of the 3 visible shares may be taken, floored to 1
        let thin = q(500.00, 500.10, 3.0, 3.0, now);
        assert_eq!(ext_buy_fill(&thin, 5.0, 2.0, now, &e).unwrap().shares, 1.0);
        // no quoted size, no fill (the minute volume does not help in extended hours)
        assert!(ext_buy_fill(&q(500.0, 500.1, 100.0, 0.0, now), 2.0, 2.0, now, &e).is_none());
        // a wider buffer lets a bigger slip through
        let wide = ExtendedHours { limit_buffer_bps: 30.0, ..on() };
        assert!(ext_buy_fill(&quote, 2.0, 10.0, now, &wide).is_some());
    }

    #[test]
    fn limit_sells_are_whole_and_marketable() {
        let e = on();
        let now = 1_000_000;
        let quote = q(500.00, 500.10, 100.0, 100.0, now);
        let f = ext_sell_fill(&quote, 2.0, 2.0, now, &e).unwrap();
        assert_eq!((f.shares, f.price), (2.0, 499.75));
        assert!(ext_sell_fill(&quote, 2.0, 10.0, now, &e).is_none(), "25 bps of slip is past the 8 bps limit");
        assert!(ext_sell_fill(&q(500.0, 500.1, 3.0, 3.0, now), 2.0, 2.0, now, &e).is_none(), "1 share of room takes less than the 2 held");
    }

    #[test]
    fn flatten_deadlines() {
        let c = Calendar::default();
        let e = on();
        let d = |home, entry: i64, e: &ExtendedHours| deadline(&c, e, home, entry, 5).map(|(t, _)| t);
        // regular positions: 15:55 by default, 19:55 when held into after hours
        assert_eq!(d(Home::Regular, ny(2026, 12, 16, 10, 0), &e), Some(ny(2026, 12, 16, 15, 55)));
        let hold = ExtendedHours { hold_into_after_hours: true, ..on() };
        assert_eq!(d(Home::Regular, ny(2026, 12, 16, 10, 0), &hold), Some(ny(2026, 12, 16, 19, 55)));
        let hold_no_post = ExtendedHours { hold_into_after_hours: true, post: false, ..on() };
        assert_eq!(d(Home::Regular, ny(2026, 12, 16, 10, 0), &hold_no_post), Some(ny(2026, 12, 16, 15, 55)), "needs after hours to be on");
        // after hours entries: 19:55, or 16:55 after an early close
        assert_eq!(d(Home::Post, ny(2026, 12, 16, 17, 0), &e), Some(ny(2026, 12, 16, 19, 55)));
        assert_eq!(d(Home::Post, ny(2026, 12, 24, 14, 0), &e), Some(ny(2026, 12, 24, 16, 55)));
        // pre-market entries: 9:25, or the regular deadline when they may convert
        assert_eq!(d(Home::Pre, ny(2026, 12, 16, 8, 0), &e), Some(ny(2026, 12, 16, 9, 25)));
        let conv = ExtendedHours { convert_pre_to_regular: true, ..on() };
        assert_eq!(d(Home::Pre, ny(2026, 12, 16, 8, 0), &conv), Some(ny(2026, 12, 16, 15, 55)));
        assert_eq!(d(Home::Regular, ny(2026, 12, 19, 10, 0), &e), None, "no market on a Saturday");
        // which positions follow an extended rule
        assert!(!extended_path(&c, &e, &pos(ny(2026, 12, 16, 10, 0))));
        assert!(extended_path(&c, &hold, &pos(ny(2026, 12, 16, 10, 0))));
        assert!(extended_path(&c, &e, &pos(ny(2026, 12, 16, 17, 0))));
        assert!(extended_path(&c, &e, &pos(ny(2026, 12, 16, 8, 0))));
        assert_eq!(home_of(&c, ny(2026, 12, 16, 17, 0)), Home::Post);
        assert_eq!(minutes_left(&c, ny(2026, 12, 16, 19, 0)), Some(60));
        assert_eq!(minutes_left(&c, ny(2026, 12, 16, 11, 0)), None);
        assert_eq!(minutes_left(&c, ny(2026, 12, 16, 9, 0)), Some(30));
    }

    fn xs() -> XSnap {
        XSnap { symbol: "QQQ".into(), post: true, minute: 17 * 60, price: 500.5, spread_bps: 2.0, bar: Bar { t: 0, o: 500.0, h: 500.6, l: 499.9, c: 500.5, v: 1000.0 }, bars_n: 30, vwap: Some(500.0), vwap_sd: Some(0.3), rsi2: Some(70.0), atr: Some(0.4), ref_close: 499.5, move_pct: Some(0.2), rvol: Some(1.8), high_prior: Some(500.4), recent_low: Some(499.9), above_sma200: Some(true), earn_score: 3.0, earn_age_min: 10.0, minutes_left: 120 }
    }

    #[test]
    fn regular_lanes_skip_with_a_reason_and_extended_lanes_run() {
        for l in ["orb5", "orb15", "vwap-pullback", "gap-and-go", "spy-last-half", "news-momentum", "rsi2-daily"] {
            assert!(skip_reason(l, true).is_some() && skip_reason(l, false).is_some(), "{l}");
            assert!(evaluate(l, &xs(), &on()).is_none(), "{l}");
            assert!(lane_note(l).starts_with("Skipped in extended hours"), "{l}");
        }
        assert!(skip_reason("vwap-reversion", true).is_none() && skip_reason("rvol-momentum", false).is_none());
        assert!(skip_reason(AH_DRIFT, false).is_some() && skip_reason(AH_DRIFT, true).is_none());
        assert!(skip_reason(PM_GAP, true).is_some() && skip_reason(PM_GAP, false).is_none());
        assert_eq!(lane_note(AH_DRIFT), "Runs after hours only.");
        assert_eq!(lane_note(PM_GAP), "Runs pre-market only.");
        assert_eq!(lane_note("rvol-momentum"), "Runs in pre-market and after hours.");
        assert!(AH_DRIFT_EVIDENCE.contains("Evidence") && PM_GAP_EVIDENCE.contains("UNVERIFIED"));
        for t in [AH_DRIFT_EVIDENCE, PM_GAP_EVIDENCE] {
            assert!(!t.contains('\u{2014}'));
        }
    }

    #[test]
    fn earnings_drift_needs_a_good_fresh_headline_and_a_holding_price() {
        let e = on();
        let s = evaluate(AH_DRIFT, &xs(), &e).unwrap();
        assert!(s.stop < 500.5 && s.target.is_some() && !s.swing && s.why.contains("earnings"));
        assert!(evaluate(AH_DRIFT, &XSnap { earn_score: 1.0, ..xs() }, &e).is_none(), "headline too weak");
        assert!(evaluate(AH_DRIFT, &XSnap { earn_age_min: 60.0, ..xs() }, &e).is_none(), "headline too old");
        assert!(evaluate(AH_DRIFT, &XSnap { move_pct: Some(0.05), ..xs() }, &e).is_none(), "no reaction yet");
        assert!(evaluate(AH_DRIFT, &XSnap { price: 499.8, ..xs() }, &e).is_none(), "under the after hours VWAP");
        assert!(evaluate(AH_DRIFT, &XSnap { post: false, ..xs() }, &e).is_none(), "not pre-market");
        assert!(evaluate(AH_DRIFT, &XSnap { earn_score: -3.0, ..xs() }, &e).is_none(), "long only");
    }

    #[test]
    fn premarket_gap_continuation_runs_in_its_window_only() {
        let e = on();
        let pm = XSnap { post: false, minute: 8 * 60 + 30, move_pct: Some(0.5), high_prior: Some(500.4), ..xs() };
        let s = evaluate(PM_GAP, &pm, &e).unwrap();
        assert!(s.target.unwrap() > pm.price && s.time_limit_min == Some(30));
        assert!(evaluate(PM_GAP, &XSnap { minute: 5 * 60, ..pm.clone() }, &e).is_none(), "too early, thin book");
        assert!(evaluate(PM_GAP, &XSnap { minute: 9 * 60 + 20, ..pm.clone() }, &e).is_none(), "too close to the open");
        assert!(evaluate(PM_GAP, &XSnap { move_pct: Some(0.1), ..pm.clone() }, &e).is_none());
        assert!(evaluate(PM_GAP, &XSnap { post: true, ..pm.clone() }, &e).is_none());
    }

    #[test]
    fn momentum_and_reversion_use_the_extended_numbers() {
        let e = on();
        assert!(evaluate("rvol-momentum", &XSnap { bar: Bar { c: 500.5, ..xs().bar }, high_prior: Some(500.4), ..xs() }, &e).is_some());
        assert!(evaluate("rvol-momentum", &XSnap { rvol: Some(1.0), ..xs() }, &e).is_none());
        let dip = XSnap { price: 499.0, bar: Bar { t: 0, o: 498.9, h: 499.2, l: 498.8, c: 499.0, v: 1000.0 }, rsi2: Some(5.0), recent_low: Some(498.8), ..xs() };
        assert!(evaluate("vwap-reversion", &dip, &e).is_some());
        assert!(evaluate("vwap-reversion", &XSnap { above_sma200: Some(false), ..dip.clone() }, &e).is_none());
        assert!(evaluate("vwap-reversion", &XSnap { bars_n: 10, ..dip }, &e).is_none(), "too few bars for a VWAP");
    }

    #[test]
    fn defaults_validate_and_old_saves_load() {
        assert!(validate(&on()).is_ok());
        assert!(on().enabled && on().pre && on().post && on().size_mult == 0.5 && on().max_spread_pct == 0.05);
        assert!(!on().hold_into_after_hours && !on().convert_pre_to_regular);
        assert!(validate(&ExtendedHours { size_mult: 2.0, ..on() }).is_err());
        assert!(validate(&ExtendedHours { max_spread_pct: 0.0, ..on() }).is_err());
        let e: ExtendedHours = serde_json::from_str(r#"{"post":false}"#).unwrap();
        assert!(!e.post && e.pre && e.enabled);
        assert_eq!(slip_bps(&SlipModel::default(), "SPY", &on()), 5.0);
    }
}
