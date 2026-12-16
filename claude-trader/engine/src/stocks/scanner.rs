//! Universe rules: a fixed list of liquid names plus a few daily "gappers" that pass measurable filters.
//! The filters are starting values from the research doc, to be tuned by the paper results. Pure functions.

use crate::config::{FocusMode, StockFocus};
use serde::{Deserialize, Serialize};

/// Liquid ETFs and mega caps that are always watched (20 names).
pub const CORE: [&str; 20] = ["SPY", "QQQ", "IWM", "DIA", "XLF", "XLK", "XLE", "SMH", "AAPL", "MSFT", "NVDA", "AMZN", "META", "GOOGL", "TSLA", "AMD", "AVGO", "NFLX", "JPM", "BAC"];

/// The free data stream allows 30 symbols at a time.
pub const STREAM_CAP: usize = 30;

/// A wider list that is only read by REST snapshots (one call) to look for gappers. Never streamed.
pub const SCAN_LIST: [&str; 60] = [
    "COIN", "PLTR", "SOFI", "UBER", "SHOP", "SNOW", "CRM", "ORCL", "INTC", "MU", "QCOM", "ADBE", "PYPL", "SQ", "ROKU", "DIS", "NKE", "BA", "GE", "F", "GM", "XOM", "CVX", "OXY", "WMT", "COST", "HD", "TGT", "V", "MA", "GS", "MS", "C", "WFC", "PFE", "MRK", "LLY", "UNH", "ABBV", "JNJ", "T", "VZ", "CSCO", "IBM", "MRVL", "ARM", "SMCI", "RIVN", "LCID", "NIO", "AAL", "DAL", "UAL", "CCL", "MARA", "RIOT", "HOOD", "DKNG", "ABNB", "TSM",
];

const EXCLUDED: [&str; 10] = ["TQQQ", "SQQQ", "UVXY", "SVXY", "SOXL", "SOXS", "TNA", "TZA", "SPXU", "UPRO"];

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Rules {
    pub min_price: f64,
    pub max_price: f64,
    pub min_dollar_volume: f64,
    pub max_spread_pct: f64,
    pub min_rvol: f64,
    pub min_atr_pct: f64,
    pub min_gap_pct: f64,
    pub max_gappers: usize,
}

impl Default for Rules {
    fn default() -> Self {
        Rules { min_price: 5.0, max_price: 500.0, min_dollar_volume: 20_000_000.0, max_spread_pct: 0.1, min_rvol: 1.5, min_atr_pct: 1.0, min_gap_pct: 2.0, max_gappers: 10 }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Candidate {
    pub symbol: String,
    pub price: f64,
    /// Average daily volume times price.
    pub avg_dollar_volume: f64,
    pub spread_pct: f64,
    pub rvol: f64,
    pub atr_pct: f64,
    pub gap_pct: f64,
}

/// Why a candidate fails, in plain words. Empty means it passes.
pub fn fail_reasons(c: &Candidate, r: &Rules) -> Vec<String> {
    let mut v = vec![];
    if EXCLUDED.contains(&c.symbol.as_str()) {
        v.push("leveraged or volatility product".to_string());
    }
    if c.price <= r.min_price {
        v.push(format!("price ${:.2} is not above ${:.2}", c.price, r.min_price));
    }
    if c.price > r.max_price {
        v.push(format!("price ${:.2} is above ${:.0}", c.price, r.max_price));
    }
    if c.avg_dollar_volume < r.min_dollar_volume {
        v.push(format!("average dollar volume ${:.1}M is under ${:.0}M", c.avg_dollar_volume / 1e6, r.min_dollar_volume / 1e6));
    }
    if c.spread_pct >= r.max_spread_pct {
        v.push(format!("spread {:.2}% is not under {:.2}%", c.spread_pct, r.max_spread_pct));
    }
    if c.rvol < r.min_rvol {
        v.push(format!("relative volume {:.1} is under {:.1}", c.rvol, r.min_rvol));
    }
    if c.atr_pct < r.min_atr_pct {
        v.push(format!("daily range {:.1}% is under {:.1}%", c.atr_pct, r.min_atr_pct));
    }
    v
}

/// Gappers pass every filter plus a gap up of at least `min_gap_pct`. Ranked by gap size times relative volume.
pub fn pick_gappers(cands: &[Candidate], r: &Rules) -> Vec<Candidate> {
    let mut ok: Vec<Candidate> = cands.iter().filter(|c| !CORE.contains(&c.symbol.as_str()) && c.gap_pct >= r.min_gap_pct && fail_reasons(c, r).is_empty()).cloned().collect();
    ok.sort_by(|a, b| (b.gap_pct * b.rvol).partial_cmp(&(a.gap_pct * a.rvol)).unwrap_or(std::cmp::Ordering::Equal).then(a.symbol.cmp(&b.symbol)));
    ok.truncate(r.max_gappers);
    ok
}

/// The streamed list: the core names first, then gappers, never more than the cap.
pub fn build_universe(gappers: &[Candidate], cap: usize) -> Vec<String> {
    let mut v: Vec<String> = CORE.iter().map(|s| s.to_string()).collect();
    for g in gappers {
        if v.len() >= cap {
            break;
        }
        if !v.contains(&g.symbol) {
            v.push(g.symbol.clone());
        }
    }
    v.truncate(cap);
    v
}

/// The streamed list for a focus setting. The focus symbols always come first. Focus mode streams only them (a light connection);
/// focusPlus and wide add the core names and then the gappers, up to the cap.
pub fn build_universe_focus(focus: &StockFocus, gappers: &[Candidate], cap: usize) -> Vec<String> {
    let mut v: Vec<String> = vec![];
    for s in &focus.symbols {
        let s = s.to_ascii_uppercase();
        if !v.contains(&s) {
            v.push(s);
        }
    }
    if focus.mode == FocusMode::Focus {
        v.truncate(cap);
        return v;
    }
    for s in build_universe(gappers, cap) {
        if v.len() >= cap {
            break;
        }
        if !v.contains(&s) {
            v.push(s);
        }
    }
    v.truncate(cap);
    v
}

/// "Stocks in play": the highest relative volume names of the day (at most `top`), and only those at or above `min_rvol`.
pub fn in_play(rvols: &[(String, f64)], top: usize, min_rvol: f64) -> Vec<String> {
    let mut v: Vec<&(String, f64)> = rvols.iter().filter(|(_, r)| *r >= min_rvol).collect();
    v.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal).then(a.0.cmp(&b.0)));
    v.into_iter().take(top).map(|(s, _)| s.clone()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cand(s: &str, gap: f64, rvol: f64) -> Candidate {
        Candidate { symbol: s.into(), price: 50.0, avg_dollar_volume: 80e6, spread_pct: 0.03, rvol, atr_pct: 2.5, gap_pct: gap }
    }

    #[test]
    fn core_list_fits_the_cap() {
        assert_eq!(CORE.len(), 20);
        assert!(CORE.len() + Rules::default().max_gappers <= STREAM_CAP);
        for s in super::super::ledger::CORE_ETFS.iter().chain(&super::super::ledger::MEGA_CAPS) {
            assert!(CORE.contains(s), "{s}");
        }
    }

    #[test]
    fn each_filter_has_a_plain_reason() {
        let r = Rules::default();
        assert!(fail_reasons(&cand("ABC", 3.0, 2.0), &r).is_empty());
        let mut c = cand("ABC", 3.0, 2.0);
        c.price = 4.0;
        assert!(fail_reasons(&c, &r)[0].contains("price"));
        c = cand("ABC", 3.0, 2.0);
        c.price = 5.0; // must be above 5
        assert_eq!(fail_reasons(&c, &r).len(), 1);
        c = cand("ABC", 3.0, 2.0);
        c.avg_dollar_volume = 5e6;
        assert!(fail_reasons(&c, &r)[0].contains("dollar volume"));
        c = cand("ABC", 3.0, 2.0);
        c.spread_pct = 0.1;
        assert!(fail_reasons(&c, &r)[0].contains("spread"));
        c = cand("ABC", 3.0, 1.4);
        assert!(fail_reasons(&c, &r)[0].contains("relative volume"));
        c = cand("ABC", 3.0, 2.0);
        c.atr_pct = 0.9;
        assert!(fail_reasons(&c, &r)[0].contains("range"));
        assert!(fail_reasons(&cand("TQQQ", 3.0, 2.0), &r)[0].contains("leveraged"));
    }

    #[test]
    fn gappers_are_ranked_and_limited_and_exclude_core_names() {
        let r = Rules { max_gappers: 2, ..Rules::default() };
        let c = vec![cand("AAA", 3.0, 2.0), cand("BBB", 6.0, 3.0), cand("CCC", 2.0, 1.6), cand("DDD", 1.0, 5.0), cand("AAPL", 9.0, 9.0)];
        let g = pick_gappers(&c, &r);
        assert_eq!(g.iter().map(|x| x.symbol.as_str()).collect::<Vec<_>>(), vec!["BBB", "AAA"]);
    }

    #[test]
    fn universe_never_goes_over_the_cap() {
        let g: Vec<Candidate> = (0..15).map(|i| cand(&format!("G{i}"), 3.0, 2.0)).collect();
        let u = build_universe(&g, STREAM_CAP);
        assert_eq!(u.len(), 30);
        assert_eq!(&u[..3], &["SPY", "QQQ", "IWM"]);
        assert!(build_universe(&[], STREAM_CAP).len() == 20);
        assert_eq!(build_universe(&g, 22).len(), 22);
        // a duplicate of a core name is not added twice
        assert_eq!(build_universe(&[cand("SPY", 3.0, 2.0)], 30).len(), 20);
    }

    #[test]
    fn focus_universe_is_light_in_focus_mode_and_starts_with_the_focus_symbols_otherwise() {
        let mut f = StockFocus::default();
        assert_eq!(build_universe_focus(&f, &[cand("GGG", 3.0, 2.0)], STREAM_CAP), vec!["SPY", "QQQ"]);
        f.symbols = vec!["qqq".into(), "TSLA".into(), "QQQ".into()];
        f.mode = FocusMode::FocusPlus;
        let u = build_universe_focus(&f, &[cand("GGG", 3.0, 2.0)], STREAM_CAP);
        assert_eq!(&u[..2], &["QQQ", "TSLA"]);
        assert!(u.contains(&"SPY".to_string()) && u.contains(&"GGG".to_string()));
        assert_eq!(u.iter().filter(|s| *s == "TSLA").count(), 1);
        assert!(u.len() <= STREAM_CAP);
        f.mode = FocusMode::Wide;
        assert_eq!(build_universe_focus(&f, &[], 22).len(), 20, "core names only when there are no gappers");
    }

    #[test]
    fn stocks_in_play_are_the_top_relative_volume_names() {
        let v = vec![("A".to_string(), 3.0), ("B".to_string(), 1.0), ("C".to_string(), 2.0), ("D".to_string(), 2.5)];
        assert_eq!(in_play(&v, 2, 1.5), vec!["A", "D"]);
        assert_eq!(in_play(&v, 10, 2.2), vec!["A", "D"]);
        assert!(in_play(&[], 5, 1.0).is_empty());
    }
}
