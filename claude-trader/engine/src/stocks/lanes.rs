//! The stock strategy lanes. Each lane is a pure function from a snapshot of one symbol to an optional entry signal.
//! All lanes look at the same snapshot of the same symbol at the same moment, so they are compared on the same trade.
//! Long only. Defaults come from docs/stocks-research.md; the evidence text says how strong the evidence is (mostly weak).

use super::indicators::{Bar, Levels};
use serde::{Deserialize, Serialize};

pub struct LaneInfo {
    pub id: &'static str,
    pub name: &'static str,
    /// Plain words, no hype: where the idea comes from and how strong the evidence is.
    pub evidence: &'static str,
    pub swing: bool,
}

pub const LANES: [LaneInfo; 11] = [
    LaneInfo { id: "orb5", name: "Opening range breakout, 5 minutes", evidence: "Published research (Zarattini, Barbon, Aziz) reports gains on high relative volume stocks, but an independent test found the gain disappears after costs. Evidence: mixed.", swing: false },
    LaneInfo { id: "orb15", name: "Opening range breakout, 15 minutes", evidence: "Same idea with a longer range. The research found the 5 minute range worked best. Evidence: weak.", swing: false },
    LaneInfo { id: "vwap-pullback", name: "VWAP trend pullback", evidence: "Trader practice, not peer reviewed research. Evidence: weak.", swing: false },
    LaneInfo { id: "vwap-reversion", name: "VWAP mean reversion", evidence: "Trader practice, not peer reviewed research. Evidence: weak.", swing: false },
    LaneInfo { id: "gap-and-go", name: "Gap and go", evidence: "Trader practice only, and the most variable setup because of halts and wide spreads. Evidence: weak. For SPY and QQQ the gap must be about 0.4% and at least a third of the daily range, with relative volume 1.2 or more (stock levels are 2%).", swing: false },
    LaneInfo { id: "rvol-momentum", name: "Relative volume momentum", evidence: "Trader practice. Evidence: weak.", swing: false },
    LaneInfo { id: "spy-last-half", name: "Last half hour (SPY, QQQ)", evidence: "Peer reviewed (Gao, Han, Li, Zhou 2018) on 1993 to 2013 data, small effect, not checked since. Evidence: moderate in the past, unknown now. The paper tested SPY; QQQ is the same idea on the other big index fund and has no paper of its own.", swing: false },
    LaneInfo { id: "news-momentum", name: "News momentum", evidence: "Most of the move happens in seconds, before a free feed and a retail order arrive. Evidence: weak. Paper only to measure it. Skipped for SPY and QQQ in focus mode, because their news is market wide.", swing: false },
    LaneInfo { id: "rsi2-daily", name: "Daily RSI(2) reversion (swing)", evidence: "Practitioner result on index funds, weaker in recent years. Held for days, so it is not day trading. Evidence: weak.", swing: true },
    LaneInfo { id: super::extended::AH_DRIFT, name: "After hours earnings drift (SPY, QQQ)", evidence: super::extended::AH_DRIFT_EVIDENCE, swing: false },
    LaneInfo { id: super::extended::PM_GAP, name: "Pre-market gap continuation (SPY, QQQ)", evidence: super::extended::PM_GAP_EVIDENCE, swing: false },
];

pub fn info(id: &str) -> Option<&'static LaneInfo> {
    LANES.iter().find(|l| l.id == id)
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct NewsInfo {
    /// Score after the freshness decay.
    pub score: f64,
    pub age_min: f64,
    pub risk_flag: bool,
}

/// Everything the lanes may look at for one symbol at one moment. Missing numbers are None and make the lane that needs them skip.
#[derive(Debug, Clone, Default)]
pub struct Snap {
    pub symbol: String,
    /// New York minutes after midnight.
    pub minute: u16,
    /// What a buy would pay (the ask).
    pub price: f64,
    pub bar: Bar,
    pub prev_bar: Bar,
    pub vwap: Option<f64>,
    pub vwap_sd: Option<f64>,
    pub ema9_5m: Option<f64>,
    pub ema20_5m: Option<f64>,
    pub rsi2_1m: Option<f64>,
    pub atr5m: Option<f64>,
    pub atr_daily: Option<f64>,
    pub rvol: Option<f64>,
    pub gap_pct: Option<f64>,
    pub levels: Levels,
    pub or5: Option<(f64, f64, bool)>,
    pub or15: Option<(f64, f64, bool)>,
    /// Highest high of the day before the current bar.
    pub day_high_prior: Option<f64>,
    /// Lowest low of the last 5 one minute bars including the current one.
    pub recent_low: Option<f64>,
    pub ret_5m_pct: Option<f64>,
    pub in_play: bool,
    pub spread_bps: f64,
    /// Percent return from the previous close to the 10:00 price.
    pub first_half_hour_ret: Option<f64>,
    pub news: Option<NewsInfo>,
    pub daily_rsi2: Option<f64>,
    pub daily_sma200: Option<f64>,
    pub daily_sma5: Option<f64>,
    pub daily_close: f64,
    /// The symbol is a focus symbol (an index ETF) in focus or focusPlus mode, so lanes use the index ETF terms below.
    pub index_terms: bool,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Params {
    pub orb_last_minute: u16,
    pub orb_atr_cap: f64,
    pub pullback_min_rvol: f64,
    pub reversion_band: f64,
    pub reversion_rsi2: f64,
    pub gap_min_pct: f64,
    pub gap_min_rvol: f64,
    pub mom_min_rvol: f64,
    pub news_min_score: f64,
    pub news_max_age_min: f64,
    pub news_min_rvol: f64,
    pub news_min_move_pct: f64,
    pub swing_rsi2: f64,
    pub swing_max_days: i64,
    pub max_spread_bps: f64,
    /// Index ETF terms (SPY, QQQ): their daily range is about 1%, so a gap of 0.4% is already a big one. Starting values, not measured.
    pub focus_gap_min_pct: f64,
    /// Also the gap must be at least this share of the daily range (ATR as percent of price), so a calm day needs a smaller gap and a wild day a bigger one.
    pub focus_gap_atr_frac: f64,
    pub focus_gap_min_rvol: f64,
    pub focus_mom_min_rvol: f64,
    /// Relative volume that makes an index ETF "in play" for the opening range lanes (stocks need the market's top names, ETFs are always liquid).
    pub focus_in_play_rvol: f64,
}

impl Default for Params {
    fn default() -> Self {
        Params { orb_last_minute: 11 * 60 + 30, orb_atr_cap: 0.5, pullback_min_rvol: 1.2, reversion_band: 2.0, reversion_rsi2: 10.0, gap_min_pct: 2.0, gap_min_rvol: 2.0, mom_min_rvol: 2.0, news_min_score: 2.0, news_max_age_min: 10.0, news_min_rvol: 2.0, news_min_move_pct: 0.3, swing_rsi2: 10.0, swing_max_days: 10, max_spread_bps: 10.0, focus_gap_min_pct: 0.4, focus_gap_atr_frac: 0.35, focus_gap_min_rvol: 1.2, focus_mom_min_rvol: 1.2, focus_in_play_rvol: 1.0 }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Signal {
    pub lane: String,
    pub symbol: String,
    pub stop: f64,
    pub target: Option<f64>,
    /// Trailing distance in dollars.
    pub trail: Option<f64>,
    pub time_limit_min: Option<i64>,
    pub swing: bool,
    pub why: String,
}

fn sig(lane: &str, s: &Snap, stop: f64, target: Option<f64>, trail: Option<f64>, limit: Option<i64>, why: String) -> Option<Signal> {
    // a stop must sit below the price with a little room (0.1%), or there is no trade
    let stop = if stop >= s.price * 0.999 { s.price * 0.998 } else { stop };
    if s.price <= 0.0 || stop <= 0.0 {
        return None;
    }
    Some(Signal { lane: lane.into(), symbol: s.symbol.clone(), stop, target, trail, time_limit_min: limit, swing: info(lane).map(|l| l.swing).unwrap_or(false), why })
}

fn orb(lane: &str, s: &Snap, p: &Params, range: Option<(f64, f64, bool)>, mins: u16) -> Option<Signal> {
    let (hi, lo, done) = range?;
    let vwap = s.vwap?;
    if !done || hi <= lo || !s.in_play || s.minute > p.orb_last_minute || s.minute < 570 + mins {
        return None;
    }
    if !(s.bar.c > hi && s.price > vwap) {
        return None;
    }
    let mut stop = lo;
    if let Some(a) = s.atr_daily {
        stop = stop.max(s.price - p.orb_atr_cap * a);
    }
    sig(lane, s, stop, None, None, None, format!("closed above the {mins} minute high {hi:.2} with relative volume {:.1}", s.rvol.unwrap_or(0.0)))
}

/// The gap size and relative volume a gap-and-go needs. Stocks: the plain settings. Index ETFs (focus symbols): a small gap is a big
/// move for them, so the gap must be at least `focus_gap_min_pct` and also at least a share of the daily range (ATR as percent of price).
pub fn gap_terms(s: &Snap, p: &Params) -> (f64, f64) {
    if !s.index_terms {
        return (p.gap_min_pct, p.gap_min_rvol);
    }
    let atr_pct = match (s.atr_daily, s.price) {
        (Some(a), px) if px > 0.0 => a / px * 100.0,
        _ => 0.0,
    };
    (p.focus_gap_min_pct.max(p.focus_gap_atr_frac * atr_pct), p.focus_gap_min_rvol)
}

/// Why a lane does not run on a focus symbol (an index ETF) in focus mode. None means it runs, on index ETF terms where they differ.
pub fn focus_skip_reason(lane: &str) -> Option<&'static str> {
    match lane {
        "news-momentum" => Some("Single headline momentum does not fit index ETFs: news about SPY or QQQ is mostly market wide (Fed, CPI, jobs, big company earnings) and moves the whole index in seconds, so there is no single ticker headline to follow. Skipped for focus symbols."),
        _ => None,
    }
}

/// Run one lane on one snapshot.
pub fn evaluate(lane: &str, s: &Snap, p: &Params) -> Option<Signal> {
    if s.price <= 0.0 || s.spread_bps > p.max_spread_bps && lane != "rsi2-daily" {
        return None;
    }
    match lane {
        "orb5" => orb(lane, s, p, s.or5, 5),
        "orb15" => orb(lane, s, p, s.or15, 15),
        "vwap-pullback" => {
            let (vwap, e9, e20, rv, low) = (s.vwap?, s.ema9_5m?, s.ema20_5m?, s.rvol?, s.recent_low?);
            if s.minute < 590 || s.minute > 930 || rv < p.pullback_min_rvol || !(s.price > vwap && e9 > e20) {
                return None;
            }
            let touched = low <= vwap * 1.001 || low <= e20 * 1.001;
            if !(touched && s.bar.c > vwap && s.bar.c > s.prev_bar.h) {
                return None;
            }
            let pad = 0.25 * s.atr5m.unwrap_or(0.0);
            let stop = low.min(vwap) - pad;
            let risk = s.price - stop;
            sig(lane, s, stop, Some(s.price + 2.0 * risk), None, Some(90), format!("pulled back to VWAP {vwap:.2} in an uptrend and turned up, relative volume {rv:.1}"))
        }
        "vwap-reversion" => {
            let (vwap, sd, rsi) = (s.vwap?, s.vwap_sd?, s.rsi2_1m?);
            if s.minute < 600 || s.minute > 930 || sd <= 0.0 || s.rvol.map(|r| r >= 3.0).unwrap_or(false) {
                return None;
            }
            let lower = vwap - p.reversion_band * sd;
            if !(s.bar.c <= lower && rsi < p.reversion_rsi2 && s.bar.c > s.bar.o) {
                return None;
            }
            if s.daily_sma200.map(|m| s.daily_close < m).unwrap_or(false) {
                return None; // below the 200 day average: a falling stock, not a dip
            }
            if vwap < s.price * 1.001 {
                return None; // no room back to VWAP
            }
            let stop = s.recent_low.unwrap_or(s.bar.l).min(s.bar.l) - 0.5 * sd;
            sig(lane, s, stop, Some(vwap), None, Some(30), format!("{:.1} deviations under VWAP with RSI(2) {rsi:.0} and the first up bar", (vwap - s.bar.c) / sd))
        }
        "gap-and-go" => {
            let (gap, rv, vwap) = (s.gap_pct?, s.rvol?, s.vwap?);
            let (min_gap, min_rv) = gap_terms(s, p);
            if gap < min_gap || rv < min_rv || s.minute < 570 || s.minute > 630 {
                return None;
            }
            let level = match (s.levels.pre_high, s.or5) {
                (Some(h), _) => h,
                (None, Some((h, _, true))) => h,
                _ => return None,
            };
            if !(s.bar.c > level && s.price > vwap) {
                return None;
            }
            let stop = if vwap < s.price * 0.998 { vwap } else { s.price * 0.99 };
            let risk = s.price - stop;
            sig(lane, s, stop, Some(s.price + 2.0 * risk), Some(risk), Some(120), format!("gapped up {gap:.1}% and broke {level:.2} on relative volume {rv:.1}"))
        }
        "rvol-momentum" => {
            let (rv, vwap, hod, atr) = (s.rvol?, s.vwap?, s.day_high_prior?, s.atr5m?);
            if rv < if s.index_terms { p.focus_mom_min_rvol } else { p.mom_min_rvol } || s.minute < 600 || s.minute > 900 || !(s.bar.c > hod && s.price > vwap) {
                return None;
            }
            sig(lane, s, s.price - 1.5 * atr, None, Some(atr), Some(45), format!("new high of the day {hod:.2} on relative volume {rv:.1}"))
        }
        "spy-last-half" => {
            let r = s.first_half_hour_ret?;
            if !matches!(s.symbol.as_str(), "SPY" | "QQQ") || !(930..=935).contains(&s.minute) || r <= 0.0 {
                return None;
            }
            sig(lane, s, s.price * 0.99, None, None, None, format!("{} rose {r:.2}% from the prior close to 10:00, so buy the last half hour", s.symbol))
        }
        "news-momentum" => {
            if s.index_terms {
                return None; // see focus_skip_reason
            }
            let n = s.news?;
            let (rv, vwap, atr, mv) = (s.rvol?, s.vwap?, s.atr5m?, s.ret_5m_pct?);
            if n.risk_flag || n.score < p.news_min_score || n.age_min > p.news_max_age_min || rv < p.news_min_rvol || mv < p.news_min_move_pct || s.price <= vwap || s.minute < 575 || s.minute > 945 {
                return None;
            }
            sig(lane, s, s.price - 1.5 * atr, Some(s.price + 3.0 * atr), None, Some(30), format!("headline score {:.1}, {:.0} minutes old, price up {mv:.1}% in 5 minutes on relative volume {rv:.1}", n.score, n.age_min))
        }
        "rsi2-daily" => {
            let (r, m) = (s.daily_rsi2?, s.daily_sma200?);
            if !(945..=955).contains(&s.minute) || r >= p.swing_rsi2 || s.daily_close <= m {
                return None;
            }
            sig(lane, s, s.price * 0.90, None, None, None, format!("daily RSI(2) {r:.1} while above the 200 day average"))
        }
        _ => None,
    }
}

/// The swing lane sells when the close is above the 5 day average, or after too many days.
pub fn swing_exit(s: &Snap, held_days: i64, p: &Params) -> bool {
    held_days >= p.swing_max_days || s.daily_sma5.map(|m| s.daily_close > m).unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bar(o: f64, h: f64, l: f64, c: f64) -> Bar {
        Bar { t: 0, o, h, l, c, v: 1000.0 }
    }

    /// A snapshot where an opening range breakout is valid, at 9:50.
    fn base() -> Snap {
        Snap {
            symbol: "AAPL".into(),
            minute: 9 * 60 + 50,
            price: 101.0,
            bar: bar(100.2, 101.0, 100.1, 100.9),
            prev_bar: bar(100.0, 100.3, 99.9, 100.2),
            vwap: Some(100.0),
            vwap_sd: Some(0.5),
            ema9_5m: Some(100.4),
            ema20_5m: Some(100.1),
            rsi2_1m: Some(60.0),
            atr5m: Some(0.4),
            atr_daily: Some(2.0),
            rvol: Some(2.5),
            gap_pct: Some(0.5),
            or5: Some((100.5, 99.5, true)),
            or15: Some((100.8, 99.2, true)),
            day_high_prior: Some(100.6),
            recent_low: Some(99.9),
            ret_5m_pct: Some(0.6),
            in_play: true,
            spread_bps: 2.0,
            daily_close: 100.9,
            ..Default::default()
        }
    }
    const P: Params = Params { orb_last_minute: 690, orb_atr_cap: 0.5, pullback_min_rvol: 1.2, reversion_band: 2.0, reversion_rsi2: 10.0, gap_min_pct: 2.0, gap_min_rvol: 2.0, mom_min_rvol: 2.0, news_min_score: 2.0, news_max_age_min: 10.0, news_min_rvol: 2.0, news_min_move_pct: 0.3, swing_rsi2: 10.0, swing_max_days: 10, max_spread_bps: 10.0, focus_gap_min_pct: 0.4, focus_gap_atr_frac: 0.35, focus_gap_min_rvol: 1.2, focus_mom_min_rvol: 1.2, focus_in_play_rvol: 1.0 };

    #[test]
    fn every_lane_has_info_and_evidence_text() {
        assert_eq!(LANES.len(), 11);
        for l in &LANES {
            assert!(l.evidence.contains("Evidence"), "{}", l.id);
            assert!(!l.evidence.contains('\u{2014}') && !l.name.contains('\u{2014}'));
            assert!(evaluate(l.id, &Snap::default(), &P).is_none());
        }
        assert!(info("rsi2-daily").unwrap().swing);
        assert!(!info("orb5").unwrap().swing);
        assert!(evaluate("nope", &base(), &P).is_none());
    }

    #[test]
    fn orb_breaks_the_range_with_stop_at_the_other_side_capped_by_atr() {
        let s = evaluate("orb5", &base(), &P).unwrap();
        // stop: range low 99.5, ATR cap 101 - 0.5*2 = 100.0, the higher one wins
        assert_eq!(s.stop, 100.0);
        assert!(s.target.is_none() && !s.swing);
        // 15 minute range is not complete before 9:45 and fails the close above 100.8
        let mut t = base();
        t.minute = 9 * 60 + 40;
        assert!(evaluate("orb15", &t, &P).is_none());
        assert!(evaluate("orb15", &base(), &P).is_some()); // close 100.9 > 100.8 and 9:50 is after the 15 minute range
        let mut t = base();
        t.bar.c = 100.4;
        assert!(evaluate("orb5", &t, &P).is_none(), "no close above the high");
        let mut t = base();
        t.in_play = false;
        assert!(evaluate("orb5", &t, &P).is_none());
        let mut t = base();
        t.minute = 11 * 60 + 31;
        assert!(evaluate("orb5", &t, &P).is_none());
        let mut t = base();
        t.vwap = Some(101.5);
        assert!(evaluate("orb5", &t, &P).is_none(), "below VWAP");
        let mut t = base();
        t.or5 = Some((100.5, 99.5, false));
        assert!(evaluate("orb5", &t, &P).is_none(), "range not finished");
        let mut t = base();
        t.spread_bps = 25.0;
        assert!(evaluate("orb5", &t, &P).is_none(), "wide spread");
    }

    #[test]
    fn vwap_pullback_needs_trend_touch_and_turn() {
        let mut s = base();
        s.minute = 11 * 60;
        s.recent_low = Some(100.0); // touched VWAP
        s.bar = bar(100.2, 101.0, 100.0, 100.9);
        s.prev_bar = bar(100.1, 100.4, 100.0, 100.2);
        let sig = evaluate("vwap-pullback", &s, &P).unwrap();
        assert!(sig.stop < 100.0 && sig.target.unwrap() > s.price);
        let mut no = s.clone();
        no.ema9_5m = Some(99.9); // downtrend
        assert!(evaluate("vwap-pullback", &no, &P).is_none());
        let mut no = s.clone();
        no.recent_low = Some(100.8); // never pulled back
        assert!(evaluate("vwap-pullback", &no, &P).is_none());
        let mut no = s.clone();
        no.rvol = Some(0.8);
        assert!(evaluate("vwap-pullback", &no, &P).is_none());
    }

    #[test]
    fn vwap_reversion_buys_a_stretched_dip_with_a_target_at_vwap() {
        let mut s = base();
        s.minute = 11 * 60;
        s.vwap = Some(102.0);
        s.vwap_sd = Some(0.5);
        s.price = 100.9;
        s.bar = bar(100.7, 101.0, 100.6, 100.9); // 2.2 deviations under, an up bar
        s.rsi2_1m = Some(5.0);
        s.recent_low = Some(100.6);
        s.rvol = Some(1.0);
        s.daily_sma200 = Some(90.0);
        let sg = evaluate("vwap-reversion", &s, &P).unwrap();
        assert_eq!(sg.target, Some(102.0));
        assert!(sg.stop < 100.6);
        let mut no = s.clone();
        no.rsi2_1m = Some(30.0);
        assert!(evaluate("vwap-reversion", &no, &P).is_none());
        let mut no = s.clone();
        no.rvol = Some(4.0);
        assert!(evaluate("vwap-reversion", &no, &P).is_none(), "news driven crash");
        let mut no = s.clone();
        no.daily_close = 85.0;
        assert!(evaluate("vwap-reversion", &no, &P).is_none(), "below the 200 day average");
        let mut no = s.clone();
        no.bar = bar(101.0, 101.0, 100.6, 100.9);
        assert!(evaluate("vwap-reversion", &no, &P).is_none(), "not an up bar");
    }

    #[test]
    fn gap_and_go_needs_gap_volume_and_a_break() {
        let mut s = base();
        s.minute = 9 * 60 + 40;
        s.gap_pct = Some(4.0);
        s.levels.pre_high = Some(100.7);
        let sg = evaluate("gap-and-go", &s, &P).unwrap();
        assert_eq!(sg.stop, 100.0); // under VWAP
        assert!(sg.target.unwrap() > 101.0 && sg.trail.is_some());
        let mut no = s.clone();
        no.gap_pct = Some(1.0);
        assert!(evaluate("gap-and-go", &no, &P).is_none());
        let mut no = s.clone();
        no.minute = 10 * 60 + 31;
        assert!(evaluate("gap-and-go", &no, &P).is_none());
        // without a premarket level the 5 minute high is used
        let mut t = s.clone();
        t.levels.pre_high = None;
        assert!(evaluate("gap-and-go", &t, &P).is_some());
        t.or5 = None;
        assert!(evaluate("gap-and-go", &t, &P).is_none());
    }

    #[test]
    fn gap_and_go_uses_small_gap_terms_for_index_etfs() {
        let mut s = base();
        s.symbol = "SPY".into();
        s.minute = 9 * 60 + 40;
        s.gap_pct = Some(0.5);
        s.rvol = Some(1.5);
        s.levels.pre_high = Some(100.7);
        assert!(evaluate("gap-and-go", &s, &P).is_none(), "a 0.5% gap is nothing for a stock");
        s.index_terms = true;
        // daily range 2.0 on a price of 101 is 1.98%; a third of it is 0.69%, so 0.5% is still too small on a wild day
        assert!(evaluate("gap-and-go", &s, &P).is_none());
        s.atr_daily = Some(1.0); // 0.99%: threshold max(0.4, 0.35 * 0.99) = 0.4
        assert!(evaluate("gap-and-go", &s, &P).is_some());
        s.gap_pct = Some(0.3);
        assert!(evaluate("gap-and-go", &s, &P).is_none(), "under 0.4%");
        s.gap_pct = Some(0.5);
        s.rvol = Some(1.1);
        assert!(evaluate("gap-and-go", &s, &P).is_none(), "relative volume under 1.2");
        let (g, rv) = gap_terms(&s, &P);
        assert!((g - 0.4).abs() < 1e-9 && rv == 1.2);
        s.index_terms = false;
        assert_eq!(gap_terms(&s, &P), (2.0, 2.0));
    }

    #[test]
    fn news_momentum_is_skipped_for_index_etfs_with_a_reason() {
        let mut s = base();
        s.minute = 10 * 60;
        s.news = Some(NewsInfo { score: 3.0, age_min: 3.0, risk_flag: false });
        assert!(evaluate("news-momentum", &s, &P).is_some());
        s.index_terms = true;
        assert!(evaluate("news-momentum", &s, &P).is_none());
        assert!(focus_skip_reason("news-momentum").unwrap().contains("market wide"));
        assert!(focus_skip_reason("orb5").is_none() && focus_skip_reason("gap-and-go").is_none());
    }

    #[test]
    fn rvol_momentum_needs_a_new_high_of_day() {
        let mut s = base();
        s.minute = 10 * 60 + 30;
        let sg = evaluate("rvol-momentum", &s, &P).unwrap();
        assert!((sg.stop - (101.0 - 0.6)).abs() < 1e-9 && sg.trail == Some(0.4));
        s.day_high_prior = Some(101.5);
        assert!(evaluate("rvol-momentum", &s, &P).is_none());
        let mut t = base();
        t.minute = 10 * 60 + 30;
        t.rvol = Some(1.9);
        assert!(evaluate("rvol-momentum", &t, &P).is_none());
        t.rvol = None;
        assert!(evaluate("rvol-momentum", &t, &P).is_none());
    }

    #[test]
    fn spy_last_half_hour_only_after_a_positive_first_half_hour() {
        let mut s = base();
        s.symbol = "SPY".into();
        s.minute = 15 * 60 + 30;
        s.first_half_hour_ret = Some(0.3);
        assert!(evaluate("spy-last-half", &s, &P).is_some());
        s.first_half_hour_ret = Some(-0.3);
        assert!(evaluate("spy-last-half", &s, &P).is_none(), "long only: skip negative days");
        s.first_half_hour_ret = Some(0.3);
        s.minute = 15 * 60 + 20;
        assert!(evaluate("spy-last-half", &s, &P).is_none());
        s.minute = 15 * 60 + 30;
        s.symbol = "QQQ".into();
        assert!(evaluate("spy-last-half", &s, &P).is_some(), "QQQ is allowed too");
        s.symbol = "AAPL".into();
        assert!(evaluate("spy-last-half", &s, &P).is_none());
    }

    #[test]
    fn news_needs_a_fresh_good_headline_and_price_confirmation() {
        let mut s = base();
        s.minute = 10 * 60;
        s.news = Some(NewsInfo { score: 3.0, age_min: 3.0, risk_flag: false });
        let sg = evaluate("news-momentum", &s, &P).unwrap();
        assert!(sg.target.unwrap() > s.price && sg.why.contains("headline score"));
        for f in [
            |s: &mut Snap| s.news = Some(NewsInfo { score: 1.0, age_min: 3.0, risk_flag: false }),
            |s: &mut Snap| s.news = Some(NewsInfo { score: 3.0, age_min: 11.0, risk_flag: false }),
            |s: &mut Snap| s.news = Some(NewsInfo { score: 3.0, age_min: 3.0, risk_flag: true }),
            |s: &mut Snap| s.ret_5m_pct = Some(0.1),
            |s: &mut Snap| s.rvol = Some(1.0),
            |s: &mut Snap| s.news = None,
        ] {
            let mut t = s.clone();
            f(&mut t);
            assert!(evaluate("news-momentum", &t, &P).is_none());
        }
    }

    #[test]
    fn daily_rsi2_swing_and_its_exit() {
        let mut s = base();
        s.symbol = "SPY".into();
        s.minute = 15 * 60 + 50;
        s.daily_rsi2 = Some(4.0);
        s.daily_sma200 = Some(95.0);
        s.daily_close = 100.0;
        s.spread_bps = 50.0; // the swing lane is not blocked by a spread at the close
        let sg = evaluate("rsi2-daily", &s, &P).unwrap();
        assert!(sg.swing && (sg.stop - 90.9).abs() < 1e-9);
        s.daily_close = 94.0;
        assert!(evaluate("rsi2-daily", &s, &P).is_none(), "below the 200 day average");
        s.daily_close = 100.0;
        s.daily_rsi2 = Some(30.0);
        assert!(evaluate("rsi2-daily", &s, &P).is_none());
        let mut e = base();
        e.daily_sma5 = Some(99.0);
        e.daily_close = 100.0;
        assert!(swing_exit(&e, 2, &P));
        e.daily_close = 98.0;
        assert!(!swing_exit(&e, 2, &P));
        assert!(swing_exit(&e, 10, &P));
    }

    #[test]
    fn a_stop_is_always_below_the_price() {
        let mut s = base();
        s.minute = 10 * 60 + 30;
        s.atr5m = Some(0.0); // zero range: stop would equal the price
        let sg = evaluate("rvol-momentum", &s, &P).unwrap();
        assert!(sg.stop < s.price * 0.999);
    }
}
