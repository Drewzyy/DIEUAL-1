//! Exit engine (Hold Timer), SPEC 6 `exits` and 11b #9-#11. Pure: it looks at one position, the market and the
//! clock and says what to sell. The 1 s loop in `trader.rs` calls it with fresh curve data.
//!
//! Percent moves are measured on the executable price: the average price the remaining tokens would fetch on the
//! curve right now (price impact included, fees excluded) against our average buy price. P/L itself is always
//! booked net of every fee. The fade exits are an idea from a single-commit repo that is now on the SPEC's do-not-use list; nothing of its code is used.

use crate::config::Config;
use crate::curve::GRADUATION_REAL_SOL;
use crate::position::Position;
use crate::pump::{Trade, SUPPLY_TOKENS};

#[derive(Debug, Clone, PartialEq)]
pub struct ExitAction {
    pub reason: String,
    /// Sell everything that is left.
    pub sell_all: bool,
    /// Otherwise: fraction (0..1) of the ORIGINAL tokens to sell now (tranche) or of the remaining ones for `fraction_of_remaining`.
    pub fraction: f64,
    pub of_remaining: bool,
    /// Tranche index that this action completes (take-profit ladder).
    pub tranche: Option<usize>,
    pub taper: bool,
}

impl ExitAction {
    pub(crate) fn all(reason: &str) -> Self {
        ExitAction { reason: reason.into(), sell_all: true, fraction: 1.0, of_remaining: true, tranche: None, taper: false }
    }
}

pub struct Market<'a> {
    pub now_ms: i64,
    /// Executable price of the remaining tokens (see module doc). Must be > 0 or the caller passes the last good one.
    pub price: f64,
    pub real_sol: f64,
    pub trades: &'a [Trade],
    /// The trade feed has been continuously connected since this time. Rules that read the ABSENCE of trades
    /// (momentum death, taper, slow rug) only run when the lookback is fully covered.
    pub feed_ok_since_ms: i64,
    pub migrated: bool,
}

/// Float slack so that exactly +20.0% (1.2x) counts as +20%.
const EPS: f64 = 1e-9;

fn buy_sol(trades: &[Trade], from: i64, to: i64) -> f64 {
    trades.iter().filter(|t| t.is_buy && t.recv_ms >= from && t.recv_ms < to).map(|t| t.sol).sum()
}

/// Real SOL reserve of the curve at entry and the highest seen since (for the SOL-reserve stops of the sprint lane).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Reserve {
    pub entry_real_sol: f64,
    pub peak_real_sol: f64,
}

/// Decide the next exit, if any. Updates the position's peak price and soft-stop timer.
pub fn evaluate(pos: &mut Position, m: &Market, cfg: &Config) -> Option<ExitAction> {
    evaluate_r(pos, m, cfg, None)
}

/// `evaluate` with the reserve numbers a lane that uses `exits.reserveStops` needs.
pub fn evaluate_r(pos: &mut Position, m: &Market, cfg: &Config, reserve: Option<Reserve>) -> Option<ExitAction> {
    let ex = &cfg.exits;
    if !pos.note_price(m.price) && pos.last_price <= 0.0 {
        return None;
    }
    let price = if m.price > 0.0 && m.price.is_finite() { m.price } else { pos.last_price };
    let pct = pos.pct(price);
    let hold = pos.hold_seconds(m.now_ms);
    let since: Vec<&Trade> = m.trades.iter().filter(|t| t.recv_ms >= pos.entry_ms).collect();

    // 1. Hard limits that never wait: max hold, migration, graduation.
    if hold >= ex.max_hold_seconds as f64 {
        return Some(ExitAction::all("max-hold"));
    }
    if ex.sell_on_migration && m.migrated {
        return Some(ExitAction::all("migration"));
    }
    if m.real_sol >= 0.9 * GRADUATION_REAL_SOL {
        return Some(ExitAction::all("graduation-90pct"));
    }

    // 1b. SOL-reserve stops (sprint lane): measured in SOL of real reserve, not in percent of price.
    if let (Some(rs), Some(r)) = (&ex.reserve_stops, reserve) {
        if m.real_sol > 0.0 {
            if r.entry_real_sol - m.real_sol >= rs.below_entry_sol - EPS {
                return Some(ExitAction::all("reserve-stop-entry"));
            }
            if r.peak_real_sol - m.real_sol >= rs.below_peak_sol - EPS {
                return Some(ExitAction::all("reserve-stop-peak"));
            }
        }
    }

    // 2. Insiders: any dev sell, a whale sell of >= whaleSellPctOfCurve of the curve, a cabal dump, a slow rug.
    if ex.exit_on_dev_sell && since.iter().any(|t| !t.is_buy && t.user == pos.creator) {
        return Some(ExitAction::all("dev-sell"));
    }
    if since.iter().any(|t| !t.is_buy && t.sol / (t.real_sol + t.sol).max(1e-9) * 100.0 >= ex.whale_sell_pct_of_curve) {
        return Some(ExitAction::all("whale-sell"));
    }
    let big_sells = m.trades.iter().filter(|t| !t.is_buy && t.recv_ms >= pos.entry_ms && m.now_ms - t.recv_ms <= 10_000 && t.tokens >= 0.03 * SUPPLY_TOKENS).count();
    if big_sells >= 3 {
        return Some(ExitAction::all("cabal-dump"));
    }
    if hold >= 60.0 && m.now_ms - m.feed_ok_since_ms >= 60_000 {
        let share = |from: i64, to: i64| -> Option<f64> {
            let w: Vec<&Trade> = m.trades.iter().filter(|t| t.recv_ms >= from && t.recv_ms < to).collect();
            if w.len() < 3 {
                return None;
            }
            let total: f64 = w.iter().map(|t| t.sol).sum();
            let sells: f64 = w.iter().filter(|t| !t.is_buy).map(|t| t.sol).sum();
            if total > 0.0 { Some(sells / total) } else { None }
        };
        let a = share(m.now_ms - 60_000, m.now_ms - 30_000);
        let b = share(m.now_ms - 30_000, m.now_ms + 1);
        if matches!((a, b), (Some(x), Some(y)) if x > 0.60 && y > 0.60) {
            return Some(ExitAction::all("slow-rug"));
        }
    }

    // 2b. Structure lanes: the stop and targets fixed at the signal (sweep-reclaim, bos-fvg, dip-reclaim).
    if let Some(a) = plan_exit(pos, m, price) {
        return Some(a);
    }

    // 3. Two-layer stop. Hard stop sells at once. Soft stop starts a recovery timer; if the price is still under
    //    the soft level when the timer ends, sell.
    if pct <= ex.hard_stop_pct + EPS {
        return Some(ExitAction::all("hard-stop"));
    }
    if ex.sell_below_average_entry && pos.tranches_done > 0 && price < pos.entry_price {
        return Some(ExitAction::all("stop-at-entry"));
    }
    if pct <= ex.soft_stop_pct + EPS {
        let started = *pos.soft_since_ms.get_or_insert(m.now_ms);
        if m.now_ms - started >= ex.soft_stop_recovery_seconds as i64 * 1000 {
            return Some(ExitAction::all("soft-stop"));
        }
    } else {
        pos.soft_since_ms = None;
    }

    // 3b. Trailing ladder (early-crowd lane): the highest step the PEAK reached sets how far the price may fall from the peak.
    if !ex.ladder_trails.is_empty() && pos.peak_price > 0.0 {
        let peak_pct = pos.pct(pos.peak_price);
        let step = ex.ladder_trails.iter().filter(|l| peak_pct >= l.at_pct - EPS).max_by(|a, b| a.at_pct.partial_cmp(&b.at_pct).unwrap_or(std::cmp::Ordering::Equal));
        if let Some(l) = step {
            if price <= pos.peak_price * (1.0 - l.trail_pct / 100.0) + 1e-15 {
                return Some(ExitAction::all("ladder-trail"));
            }
        }
    }

    // 3c. Opt-in research rules (Lab replays only; None in every shipped lane).
    if let Some(s) = &ex.stale_exit {
        if pos.tranches_done == 0 && hold >= s.after_seconds as f64 && pct < s.below_pct {
            return Some(ExitAction::all("stale"));
        }
    }
    if let Some(d) = &ex.decay_trail {
        if pos.peak_price > pos.entry_price && d.over_seconds > 0 {
            let f = (hold / d.over_seconds as f64).clamp(0.0, 1.0);
            let trail = d.start_pct + (d.end_pct - d.start_pct) * f;
            if price <= pos.peak_price * (1.0 - trail / 100.0) {
                return Some(ExitAction::all("decay-trail"));
            }
        }
    }
    if let Some(v) = &ex.volume_dry {
        let w = v.window_seconds as i64 * 1000;
        if w > 0 && hold >= v.min_hold_seconds as f64 && m.now_ms - m.feed_ok_since_ms >= w && pos.entry_ms - m.feed_ok_since_ms >= w {
            let base = buy_sol(m.trades, pos.entry_ms - w, pos.entry_ms);
            let recent = buy_sol(m.trades, m.now_ms - w, m.now_ms + 1);
            if base > 0.0 && recent < base * v.below_pct / 100.0 {
                return Some(ExitAction::all("volume-dry"));
            }
        }
    }

    // 4. Take-profit ladder, then the trailing stop on the last piece.
    let done = pos.tranches_done as usize;
    if done < ex.tranches.len() {
        let t = &ex.tranches[done];
        if pct >= t.at_pct - EPS {
            return Some(ExitAction { reason: format!("take-profit-{}", done + 1), sell_all: false, fraction: t.sell_pct / 100.0, of_remaining: false, tranche: Some(done), taper: false });
        }
    } else if pos.peak_price > 0.0 && price <= pos.peak_price * (1.0 - ex.trailing_stop_pct / 100.0) {
        return Some(ExitAction::all("trailing-stop"));
    }

    // 5. Fade exits.
    let st = &ex.stall_exit;
    if pos.tranches_done == 0 && hold >= st.from_seconds as f64 && hold <= st.to_seconds as f64 && pct < st.min_pct {
        return Some(ExitAction::all("stall"));
    }
    // NOTE (review finding, left unchanged on purpose: no trading values change in the bug-fix pass): with the shipped main-lane
    // values (hardStopPct -15, softStopPct -10 held 15 s, bleederExit.belowPct -20) this rule can practically never fire, because the
    // hard and soft stops above sell first; only a gap through -15 to under -20 inside one tick reaches it, and the hard stop still wins.
    // To make it live, set exits.bleederExit.belowPct between the soft and hard stop (for example -12), or drop the rule.
    let b = &ex.bleeder_exit;
    if hold > b.after_seconds as f64 && pct < b.below_pct && pos.pct(pos.peak_price) <= b.peak_never_above_pct {
        return Some(ExitAction::all("bleeder"));
    }
    let vt = &ex.volume_taper;
    let w = vt.window_seconds as i64 * 1000;
    let k = vt.declining_windows.max(2) as i64;
    if !pos.taper_done && hold >= (k * vt.window_seconds as i64) as f64 && m.now_ms - m.feed_ok_since_ms >= k * w {
        // windows oldest -> newest
        let vols: Vec<f64> = (0..k).map(|i| buy_sol(m.trades, m.now_ms - (k - i) * w, m.now_ms - (k - i - 1) * w + if i == k - 1 { 1 } else { 0 })).collect();
        let declining = vols.windows(2).all(|p| p[1] < p[0]);
        if declining && vols[0] > 0.0 && *vols.last().unwrap() < vols[0] * vt.last_below_baseline_pct / 100.0 {
            return Some(ExitAction { reason: "volume-taper".into(), sell_all: false, fraction: vt.sell_pct / 100.0, of_remaining: true, tranche: None, taper: true });
        }
    }
    let md = &ex.momentum_death;
    let look = md.lookback_seconds as i64 * 1000;
    if hold >= md.after_hold_seconds as f64 && m.now_ms - m.feed_ok_since_ms >= look {
        let buys = m.trades.iter().filter(|t| t.is_buy && m.now_ms - t.recv_ms <= look && m.now_ms >= t.recv_ms).count() as f64;
        let per_min = buys * 60_000.0 / look as f64;
        if per_min < md.min_buys_per_minute {
            return Some(ExitAction::all("momentum-death"));
        }
    }
    None
}

/// The levels of a structure lane's plan. The stop is an absolute price; R is the entry price minus the stop; the half sale and the
/// final target are multiples of R. After the half sale the stop trails under the lowest low of the last few finished candles and
/// only moves up. Prices are the executable prices of the remaining tokens, like every other exit.
fn plan_exit(pos: &mut Position, m: &Market, price: f64) -> Option<ExitAction> {
    let plan = pos.plan.clone()?;
    let entry = pos.entry_price;
    if plan.trail_candle_secs > 0 && plan.trail_candles > 0 && pos.tranches_done >= 1 {
        let cs = crate::setups::candles(m.trades, pos.entry_ms, plan.trail_candle_secs as i64 * 1000, m.now_ms);
        if cs.len() >= plan.trail_candles as usize {
            let lvl = cs[cs.len() - plan.trail_candles as usize..].iter().map(|c| c.low).fold(f64::MAX, f64::min);
            if let Some(p) = pos.plan.as_mut() {
                if lvl.is_finite() && lvl > p.trail_level {
                    p.trail_level = lvl;
                }
            }
        }
    }
    let trail = pos.plan.as_ref().map(|p| p.trail_level).unwrap_or(0.0);
    let stop = plan.stop_price.max(trail);
    if stop > 0.0 && price <= stop {
        return Some(ExitAction::all(if trail > plan.stop_price { "swing-trail" } else { "structure-stop" }));
    }
    let r = entry - plan.stop_price;
    if r <= 0.0 {
        return None;
    }
    if plan.final_r > 0.0 && price >= entry + plan.final_r * r - 1e-18 {
        return Some(ExitAction::all(&format!("target-{}r", plan.final_r)));
    }
    if plan.half_at_r > 0.0 && pos.tranches_done == 0 && price >= entry + plan.half_at_r * r - 1e-18 {
        return Some(ExitAction { reason: format!("take-profit-{}r", plan.half_at_r), sell_all: false, fraction: plan.half_sell_pct / 100.0, of_remaining: false, tranche: Some(0), taper: false });
    }
    None
}

/// Price levels for the chart and the Open Positions row.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Levels {
    pub soft_stop: f64,
    pub hard_stop: f64,
    pub take_profits: Vec<f64>,
}

pub fn levels(pos: &Position, cfg: &Config) -> Levels {
    let e = pos.entry_price;
    // a lane with SOL-reserve stops has no percent stop lines to draw
    let line = |pct: f64| if pct <= -99.0 { 0.0 } else { e * (1.0 + pct / 100.0) };
    let mut l = Levels {
        soft_stop: line(cfg.exits.soft_stop_pct),
        hard_stop: line(cfg.exits.hard_stop_pct),
        take_profits: cfg.exits.tranches.iter().map(|t| e * (1.0 + t.at_pct / 100.0)).collect(),
    };
    if let Some(p) = &pos.plan {
        // a structure lane: the stop is the plan's price and the targets are multiples of R
        l.hard_stop = l.hard_stop.max(p.stop_price.max(p.trail_level));
        let r = e - p.stop_price;
        if r > 0.0 {
            for m in [p.half_at_r, p.final_r] {
                if m > 0.0 {
                    l.take_profits.push(e + m * r);
                }
            }
        }
    }
    l
}

/// Plain-language "what happens next" for the Open Positions widget.
pub fn next_action(pos: &Position, price: f64, now_ms: i64, cfg: &Config) -> String {
    let ex = &cfg.exits;
    let pct = pos.pct(price);
    let hold = pos.hold_seconds(now_ms);
    let left = (ex.max_hold_seconds as f64 - hold).max(0.0);
    if let Some(s) = pos.soft_since_ms {
        let wait = (ex.soft_stop_recovery_seconds as f64 - (now_ms - s) as f64 / 1000.0).max(0.0);
        return format!("Under the soft stop: sells in {wait:.0} s unless it recovers above {:+.0}%", ex.soft_stop_pct);
    }
    if let Some(pl) = &pos.plan {
        let r = pos.entry_price - pl.stop_price;
        let at = |m: f64| pos.entry_price + m * r;
        let mut t = format!("Structure stop at {:.3e} (R is {:.1}% of the entry).", pl.stop_price.max(pl.trail_level), if pos.entry_price > 0.0 { r / pos.entry_price * 100.0 } else { 0.0 });
        if pl.half_at_r > 0.0 && pos.tranches_done == 0 {
            t += &format!(" Sells {:.0}% at {}R ({:.3e}).", pl.half_sell_pct, pl.half_at_r, at(pl.half_at_r));
        }
        if pl.final_r > 0.0 {
            t += &format!(" Sells the rest at {}R ({:.3e}).", pl.final_r, at(pl.final_r));
        }
        return format!("{t} Now {pct:+.1}%. Max hold in {left:.0} s");
    }
    if let Some(rs) = &ex.reserve_stops {
        return format!("Holding for graduation: sells at 90% of graduation, or if the SOL in the curve falls {:.0} SOL under its entry level or {:.0} SOL under its peak (now {pct:+.1}%). Max hold in {left:.0} s", rs.below_entry_sol, rs.below_peak_sol);
    }
    if !ex.ladder_trails.is_empty() {
        let peak_pct = pos.pct(pos.peak_price);
        let armed = ex.ladder_trails.iter().filter(|l| peak_pct >= l.at_pct).last();
        return match armed {
            Some(l) => format!("Trailing: sells everything if the price drops {:.0}% from its peak (now {pct:+.1}%). Stop {:+.0}%. Max hold in {left:.0} s", l.trail_pct, ex.hard_stop_pct),
            None => format!("Waiting for {:+.0}% to start the trailing ladder (now {pct:+.1}%). Stop {:+.0}%. Max hold in {left:.0} s", ex.ladder_trails[0].at_pct, ex.hard_stop_pct),
        };
    }
    let done = pos.tranches_done as usize;
    if done < ex.tranches.len() {
        let t = &ex.tranches[done];
        format!("Sell {:.0}% at {:+.0}% (now {pct:+.1}%). Hard stop {:+.0}%. Max hold in {left:.0} s", t.sell_pct, t.at_pct, ex.hard_stop_pct)
    } else {
        format!("Trailing stop: sells the last piece if the price drops {:.0}% from its peak. Max hold in {left:.0} s", ex.trailing_stop_pct)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::position::PosState;

    pub fn cfg() -> Config {
        Config::from_json(include_str!("../../config.json")).unwrap()
    }

    const T0: i64 = 1_000_000;

    pub fn pos() -> Position {
        let mut p = Position::new_buying("momentum", "MINT", "TST", "CREATOR", "CURVE", 0.1, T0, 150.0);
        p.fill_buy(1.0e-7, 1_000_000.0, 7000.0, &Default::default(), 0.0).unwrap();
        p.entry_ms = T0;
        p
    }

    fn tr(user: &str, buy: bool, ms: i64, sol: f64, real: f64) -> Trade {
        Trade { mint: "MINT".into(), user: user.into(), is_buy: buy, sol, tokens: sol * 1.0e7, slot: (ms / 400) as u64, signature: format!("{ms}{user}{buy}"), recv_ms: ms, v_sol: 40.0, v_tokens: 7.0e8, real_sol: real, ..Default::default() }
    }

    fn run(p: &mut Position, secs: f64, pct: f64, trades: &[Trade]) -> Option<ExitAction> {
        let m = Market { now_ms: T0 + (secs * 1000.0) as i64, price: p.entry_price * (1.0 + pct / 100.0), real_sol: 20.0, trades, feed_ok_since_ms: 0, migrated: false };
        evaluate(p, &m, &cfg())
    }

    /// A steady stream of buys so the fade exits stay quiet: one buy every 2 s from T0 on.
    fn busy(until_s: i64) -> Vec<Trade> {
        (0..until_s / 2).map(|i| tr(&format!("w{i}"), true, T0 + i * 2000, 0.5, 20.0)).collect()
    }

    /// The shipped exits with the percent stops, ladder and fades out of the way, so only the rule under test can fire.
    fn quiet_cfg() -> Config {
        let mut c = cfg();
        let e = &mut c.exits;
        e.max_hold_seconds = 3000;
        e.tranches = vec![];
        e.trailing_stop_pct = 100.0;
        e.soft_stop_pct = -100.0;
        e.hard_stop_pct = -100.0;
        e.stall_exit.from_seconds = 1_000_000;
        e.stall_exit.to_seconds = 1_000_001;
        e.bleeder_exit.after_seconds = 1_000_000;
        e.volume_taper.last_below_baseline_pct = 0.0;
        e.momentum_death.min_buys_per_minute = 0.0;
        c
    }

    fn run_with_cfg(c: &Config, p: &mut Position, secs: f64, pct: f64, trades: &[Trade]) -> Option<ExitAction> {
        let m = Market { now_ms: T0 + (secs * 1000.0) as i64, price: p.entry_price * (1.0 + pct / 100.0), real_sol: 20.0, trades, feed_ok_since_ms: 0, migrated: false };
        evaluate(p, &m, c)
    }

    #[test]
    fn the_research_rules_are_off_in_the_shipped_config() {
        let c = cfg();
        assert!(c.exits.stale_exit.is_none() && c.exits.decay_trail.is_none() && c.exits.volume_dry.is_none());
        assert!(!c.learning.lab_extra_exit_sets);
    }

    #[test]
    fn stale_exit_sells_a_position_that_is_still_under_the_gain_after_the_time() {
        let mut c = quiet_cfg();
        c.exits.stale_exit = Some(crate::config::StaleExit { after_seconds: 300, below_pct: 10.0 });
        let tr = busy(400);
        let mut p = pos();
        assert_eq!(run_with_cfg(&c, &mut p, 299.0, 5.0, &tr), None);
        assert_eq!(run_with_cfg(&c, &mut p, 300.0, 5.0, &tr).unwrap().reason, "stale");
        let mut q = pos();
        assert_eq!(run_with_cfg(&c, &mut q, 301.0, 12.0, &tr), None, "a position that is up enough is kept");
        let mut z = pos();
        assert_eq!(run_with_cfg(&quiet_cfg(), &mut z, 301.0, 5.0, &tr), None, "off by default");
    }

    #[test]
    fn decay_trail_tightens_with_the_hold_time() {
        let mut c = quiet_cfg();
        c.exits.decay_trail = Some(crate::config::DecayTrail { start_pct: 40.0, end_pct: 10.0, over_seconds: 100 });
        let tr = busy(200);
        // peak +100% at 10 s, then a 20% fall from the peak (price +60%)
        let mut early = pos();
        assert_eq!(run_with_cfg(&c, &mut early, 10.0, 100.0, &tr), None);
        assert_eq!(run_with_cfg(&c, &mut early, 11.0, 60.0, &tr), None, "40% to 31% allowed early on, a 20% fall is fine");
        let mut late = pos();
        assert_eq!(run_with_cfg(&c, &mut late, 10.0, 100.0, &tr), None);
        assert_eq!(run_with_cfg(&c, &mut late, 100.0, 60.0, &tr).unwrap().reason, "decay-trail");
    }

    #[test]
    fn volume_dry_sells_when_buying_fades_against_the_entry_window() {
        let mut c = quiet_cfg();
        c.exits.volume_dry = Some(crate::config::VolumeDry { window_seconds: 30, min_hold_seconds: 30, below_pct: 25.0 });
        // 30 SOL of buying in the 30 s before entry, then almost nothing
        let mut tr: Vec<Trade> = (0..15).map(|i| tr("a", true, T0 - 30_000 + i * 2000, 2.0, 20.0)).collect();
        tr.push(tr_at(T0 + 40_000, 0.1));
        let mut p = pos();
        assert_eq!(run_with_cfg(&c, &mut p, 20.0, 0.0, &tr), None, "too early in the hold");
        assert_eq!(run_with_cfg(&c, &mut p, 50.0, 0.0, &tr).unwrap().reason, "volume-dry");
        // buying that keeps up is left alone
        let mut busy_tr = tr.clone();
        busy_tr.extend((0..20).map(|i| tr_at(T0 + 25_000 + i * 1500, 2.0)));
        let mut q = pos();
        assert_eq!(run_with_cfg(&c, &mut q, 50.0, 0.0, &busy_tr), None);
    }

    #[test]
    fn hard_stop_sells_at_once() {
        let mut p = pos();
        let tr = busy(30);
        assert_eq!(run(&mut p, 5.0, -14.0, &tr), None);
        let a = run(&mut p, 6.0, -15.0, &tr).unwrap();
        assert_eq!(a.reason, "hard-stop");
        assert!(a.sell_all);
    }

    #[test]
    fn soft_stop_waits_15_seconds_then_sells_and_recovery_resets_timer() {
        let mut p = pos();
        let tr = busy(60);
        assert_eq!(run(&mut p, 10.0, -11.0, &tr), None); // timer starts
        assert_eq!(p.soft_since_ms, Some(T0 + 10_000));
        assert_eq!(run(&mut p, 24.9, -12.0, &tr), None); // 14.9 s: still waiting
        let a = run(&mut p, 25.0, -12.0, &tr).unwrap(); // 15 s
        assert_eq!(a.reason, "soft-stop");
        // recovery above -10 before 15 s resets the timer
        let mut q = pos();
        assert_eq!(run(&mut q, 10.0, -11.0, &tr), None);
        assert_eq!(run(&mut q, 18.0, -5.0, &tr), None);
        assert_eq!(q.soft_since_ms, None);
        assert_eq!(run(&mut q, 20.0, -11.0, &tr), None);
        assert_eq!(run(&mut q, 34.0, -11.0, &tr), None); // only 14 s since the new start
        assert_eq!(run(&mut q, 35.0, -11.0, &tr).unwrap().reason, "soft-stop");
    }

    #[test]
    fn hard_stop_beats_soft_timer() {
        let mut p = pos();
        let tr = busy(60);
        assert_eq!(run(&mut p, 10.0, -11.0, &tr), None);
        assert_eq!(run(&mut p, 11.0, -16.0, &tr).unwrap().reason, "hard-stop");
    }

    #[test]
    fn take_profit_ladder_40_30_20_then_trailing_10() {
        let mut p = pos();
        let tr = busy(200);
        assert_eq!(run(&mut p, 10.0, 19.0, &tr), None);
        let a = run(&mut p, 11.0, 20.0, &tr).unwrap();
        assert_eq!((a.reason.as_str(), a.fraction, a.of_remaining, a.tranche), ("take-profit-1", 0.40, false, Some(0)));
        p.tranches_done = 1;
        assert_eq!(run(&mut p, 12.0, 39.0, &tr), None);
        let a = run(&mut p, 13.0, 40.0, &tr).unwrap();
        assert_eq!((a.reason.as_str(), a.fraction), ("take-profit-2", 0.30));
        p.tranches_done = 2;
        let a = run(&mut p, 14.0, 61.0, &tr).unwrap();
        assert_eq!((a.reason.as_str(), a.fraction), ("take-profit-3", 0.20));
        p.tranches_done = 3;
        // last 10%: trailing stop 10% from the peak
        assert_eq!(run(&mut p, 15.0, 80.0, &tr), None); // new peak at +80%
        assert_eq!(run(&mut p, 16.0, 73.0, &tr), None); // -3.9% from the peak
        let a = run(&mut p, 17.0, 60.0, &tr).unwrap(); // 1.6/1.8 = -11.1% from the peak
        assert_eq!(a.reason, "trailing-stop");
        assert!(a.sell_all);
        // the ladder sums to 90%, leaving 10% for the trailing stop
        let sum: f64 = cfg().exits.tranches.iter().map(|t| t.sell_pct).sum();
        assert_eq!(sum, 90.0);
    }

    #[test]
    fn max_hold_300_seconds_sells_everything() {
        let mut p = pos();
        let tr = busy(400);
        assert_eq!(run(&mut p, 299.0, 5.0, &tr), None);
        let a = run(&mut p, 300.0, 5.0, &tr).unwrap();
        assert_eq!(a.reason, "max-hold");
        assert!(a.sell_all);
        // even a position that is up 15% is sold at 300 s (no exceptions)
        let mut q = pos();
        assert_eq!(run(&mut q, 301.0, 15.0, &tr).unwrap().reason, "max-hold");
    }

    #[test]
    fn stall_exit_between_60_and_90_seconds_under_3_pct() {
        let tr = busy(200);
        let mut p = pos();
        assert_eq!(run(&mut p, 59.0, 2.0, &tr), None);
        assert_eq!(run(&mut p, 60.0, 2.0, &tr).unwrap().reason, "stall");
        let mut q = pos();
        assert_eq!(run(&mut q, 70.0, 3.5, &tr), None);
        let mut r = pos();
        assert_eq!(run(&mut r, 91.0, 2.0, &tr), None); // window over
    }

    #[test]
    fn bleeder_exit_after_120_s_below_minus_20_with_peak_never_above_20() {
        // hard stop would normally fire first, so run with the stops far away
        let mut c = cfg();
        c.exits.hard_stop_pct = -50.0;
        c.exits.soft_stop_pct = -45.0;
        let tr = busy(200);
        let mut p = pos();
        let m = |secs: f64, pct: f64| Market { now_ms: T0 + (secs * 1000.0) as i64, price: 1.0e-7 * (1.0 + pct / 100.0), real_sol: 20.0, trades: &tr, feed_ok_since_ms: 0, migrated: false };
        assert_eq!(evaluate(&mut p, &m(100.0, -25.0), &c), None);
        assert_eq!(evaluate(&mut p, &m(121.0, -19.0), &c), None);
        assert_eq!(evaluate(&mut p, &m(122.0, -21.0), &c).unwrap().reason, "bleeder");
        // if the peak was ever above +20% the rule does not fire
        let mut q = pos();
        evaluate(&mut q, &m(30.0, 25.0), &c);
        assert!(q.pct(q.peak_price) > 20.0);
        let r = evaluate(&mut q, &m(130.0, -21.0), &c);
        assert_ne!(r.map(|a| a.reason), Some("bleeder".to_string()));
    }

    #[test]
    fn volume_taper_sells_half_after_three_falling_windows() {
        // buy volume per 10 s window: 3.0, 2.0, 1.0 (last is 33% of baseline, under 50%)
        let now = T0 + 100_000;
        let mut tr = vec![];
        for (w, vol) in [(3, 3.0), (2, 2.0), (1, 1.0)] {
            for i in 0..3 {
                tr.push(tr_at(now - w * 10_000 + i * 2_000 + 500, vol / 3.0));
            }
        }
        // keep momentum-death quiet: plenty of buys inside 45 s
        let mut p = pos();
        let m = Market { now_ms: now, price: 1.05e-7, real_sol: 20.0, trades: &tr, feed_ok_since_ms: 0, migrated: false };
        let a = evaluate(&mut p, &m, &cfg()).unwrap();
        assert_eq!(a.reason, "volume-taper");
        assert!(a.taper && !a.sell_all && a.of_remaining);
        assert_eq!(a.fraction, 0.5);
        // not falling enough: 3.0, 2.0, 1.8 (60% of baseline)
        let mut tr2 = vec![];
        for (w, vol) in [(3, 3.0), (2, 2.0), (1, 1.8)] {
            for i in 0..3 {
                tr2.push(tr_at(now - w * 10_000 + i * 2_000 + 500, vol / 3.0));
            }
        }
        let mut q = pos();
        let m2 = Market { now_ms: now, price: 1.05e-7, real_sol: 20.0, trades: &tr2, feed_ok_since_ms: 0, migrated: false };
        assert_eq!(evaluate(&mut q, &m2, &cfg()), None);
        // once done it does not repeat
        let mut r = pos();
        r.taper_done = true;
        assert_eq!(evaluate(&mut r, &m, &cfg()), None);
    }

    fn tr_at(ms: i64, sol: f64) -> Trade {
        tr("buyer", true, ms, sol, 20.0)
    }

    #[test]
    fn reserve_stops_sell_when_the_real_reserve_falls_20_below_entry_or_40_below_the_peak() {
        let mut c = cfg();
        c.exits = Config::from_json(include_str!("../../config.json")).unwrap().sprint.lane_config(&c).exits;
        let mut p = pos();
        let tr: Vec<Trade> = vec![];
        let at = |real: f64, secs: f64| Market { now_ms: T0 + (secs * 1000.0) as i64, price: 1.0e-7, real_sol: real, trades: &tr, feed_ok_since_ms: 0, migrated: false };
        let r = |entry: f64, peak: f64| Some(Reserve { entry_real_sol: entry, peak_real_sol: peak });
        // in at 45 SOL, now 30: 15 below entry, fine
        assert!(evaluate_r(&mut p, &at(30.0, 10.0), &c, r(45.0, 45.0)).is_none());
        // 25 SOL: 20 below entry
        assert_eq!(evaluate_r(&mut p, &at(25.0, 11.0), &c, r(45.0, 45.0)).unwrap().reason, "reserve-stop-entry");
        // climbed to 70 then fell to 31: 39 below the peak is fine, 29.9 is 40.1 below
        assert!(evaluate_r(&mut p, &at(31.0, 12.0), &c, r(45.0, 70.0)).is_none());
        assert_eq!(evaluate_r(&mut p, &at(29.9, 13.0), &c, r(45.0, 70.0)).unwrap().reason, "reserve-stop-peak");
        // a 15 percent price drop does not sell this lane (the percent stops are off), the main lane's config would
        let mut p2 = pos();
        let m = Market { now_ms: T0 + 20_000, price: p2.entry_price * 0.80, real_sol: 44.0, trades: &tr, feed_ok_since_ms: 0, migrated: false };
        assert!(evaluate_r(&mut p2, &m, &c, r(45.0, 45.0)).is_none());
        let mut p3 = pos();
        assert_eq!(evaluate(&mut p3, &m, &cfg()).unwrap().reason, "hard-stop");
        // 90% of graduation still sells it: that is the exit this lane is built around
        let mut p4 = pos();
        let grad = Market { now_ms: T0 + 30_000, price: p4.entry_price * 2.0, real_sol: 76.6, trades: &tr, feed_ok_since_ms: 0, migrated: false };
        assert_eq!(evaluate_r(&mut p4, &grad, &c, r(45.0, 76.6)).unwrap().reason, "graduation-90pct");
        // without reserve numbers (restart before the entry level was known) the reserve stops simply do not run
        let mut p5 = pos();
        assert!(evaluate_r(&mut p5, &at(1.0, 40.0), &c, None).is_none());
        // and the main lane config has no reserve stops at all
        assert!(cfg().exits.reserve_stops.is_none());
    }

    #[test]
    fn the_sprint_lane_holds_past_five_minutes_but_not_past_its_own_limit() {
        let mut c = cfg();
        c.exits = Config::from_json(include_str!("../../config.json")).unwrap().sprint.lane_config(&c).exits;
        let tr: Vec<Trade> = vec![];
        let mut p = pos();
        let m = |secs: f64| Market { now_ms: T0 + (secs * 1000.0) as i64, price: 1.0e-7, real_sol: 50.0, trades: &tr, feed_ok_since_ms: T0, migrated: false };
        assert!(evaluate_r(&mut p, &m(400.0), &c, Some(Reserve { entry_real_sol: 50.0, peak_real_sol: 50.0 })).is_none());
        assert_eq!(evaluate_r(&mut p, &m(600.0), &c, Some(Reserve { entry_real_sol: 50.0, peak_real_sol: 50.0 })).unwrap().reason, "max-hold");
    }


    #[test]
    fn momentum_death_after_90_s_with_under_half_a_buy_per_minute() {
        let mut p = pos();
        // one buy at 30 s only: nothing in the last 45 s of a 100 s hold
        let tr = vec![tr_at(T0 + 30_000, 0.5)];
        assert_eq!(run(&mut p, 80.0, 10.0, &tr), None); // before 90 s
        let a = run(&mut p, 100.0, 10.0, &tr).unwrap();
        assert_eq!(a.reason, "momentum-death");
        // a buy inside the last 45 s keeps it alive (1 buy/45 s = 1.33 per minute)
        let tr2 = vec![tr_at(T0 + 70_000, 0.5)];
        let mut q = pos();
        assert_eq!(run(&mut q, 100.0, 10.0, &tr2), None);
        // a feed gap (not connected for the whole lookback) suppresses the rule
        let mut r = pos();
        let m = Market { now_ms: T0 + 100_000, price: 1.1e-7, real_sol: 20.0, trades: &tr, feed_ok_since_ms: T0 + 80_000, migrated: false };
        assert_eq!(evaluate(&mut r, &m, &cfg()), None);
    }

    #[test]
    fn dev_sell_whale_sell_cabal_and_slow_rug_exit_at_once() {
        let tr_ok = busy(120);
        // any dev sell
        let mut p = pos();
        let mut t = tr_ok.clone();
        t.push(tr("CREATOR", false, T0 + 20_000, 0.01, 20.0));
        assert_eq!(run(&mut p, 21.0, 5.0, &t).unwrap().reason, "dev-sell");
        // a dev sell before entry is ignored
        let mut q = pos();
        let mut t2 = tr_ok.clone();
        t2.push(tr("CREATOR", false, T0 - 5_000, 0.5, 20.0));
        assert_eq!(run(&mut q, 21.0, 5.0, &t2), None);
        // whale: sells 3% of the curve (0.6 SOL of 20.6)
        let mut w = pos();
        let mut t3 = tr_ok.clone();
        t3.push(tr("whale", false, T0 + 20_000, 0.7, 20.0));
        assert_eq!(run(&mut w, 21.0, 5.0, &t3).unwrap().reason, "whale-sell");
        let mut w2 = pos();
        let mut t4 = tr_ok.clone();
        t4.push(tr("small", false, T0 + 20_000, 0.3, 20.0)); // 1.5%
        assert_eq!(run(&mut w2, 21.0, 5.0, &t4), None);
        // cabal: three sells each over 3% of supply (30M tokens) inside 10 s
        let mut c = pos();
        let mut t5 = busy(60);
        for i in 0..3 {
            let mut s = tr(&format!("cab{i}"), false, T0 + 20_000 + i * 1000, 0.1, 20.0);
            s.tokens = 31_000_000.0;
            t5.push(s);
        }
        assert_eq!(run(&mut c, 25.0, 5.0, &t5).unwrap().reason, "cabal-dump");
        // slow rug: sells dominate two consecutive 30 s windows
        let mut s = pos();
        let mut t6 = vec![];
        for i in 0..8 {
            t6.push(tr(&format!("a{i}"), false, T0 + 5_000 + i * 3_000, 0.2, 20.0));
            t6.push(tr(&format!("b{i}"), false, T0 + 30_000 + i * 3_000, 0.2, 20.0));
        }
        t6.push(tr("buyer", true, T0 + 40_000, 0.1, 20.0));
        t6.push(tr("buyer2", true, T0 + 60_000, 0.1, 20.0));
        assert_eq!(run(&mut s, 64.0, 2.0, &t6).map(|a| a.reason), Some("slow-rug".to_string()));
    }

    #[test]
    fn graduation_migration_and_stop_at_entry() {
        let tr = busy(100);
        let mut p = pos();
        let m = Market { now_ms: T0 + 10_000, price: 1.2e-7, real_sol: 76.6, trades: &tr, feed_ok_since_ms: 0, migrated: false };
        assert_eq!(evaluate(&mut p, &m, &cfg()).unwrap().reason, "graduation-90pct");
        let mut q = pos();
        let m = Market { now_ms: T0 + 10_000, price: 1.0e-7, real_sol: 20.0, trades: &tr, feed_ok_since_ms: 0, migrated: true };
        assert_eq!(evaluate(&mut q, &m, &cfg()).unwrap().reason, "migration");
        // after TP1, falling under the entry price sells the rest
        let mut r = pos();
        r.tranches_done = 1;
        assert_eq!(run(&mut r, 20.0, -1.0, &tr).unwrap().reason, "stop-at-entry");
    }

    #[test]
    fn zero_price_never_overwrites_last_price() {
        let mut p = pos();
        let tr = busy(20);
        run(&mut p, 5.0, 5.0, &tr);
        let good = p.last_price;
        assert!(good > 0.0);
        let m = Market { now_ms: T0 + 6_000, price: 0.0, real_sol: 20.0, trades: &tr, feed_ok_since_ms: 0, migrated: false };
        let _ = evaluate(&mut p, &m, &cfg());
        assert_eq!(p.last_price, good);
        assert!(!p.note_price(0.0) && !p.note_price(f64::NAN));
        assert_eq!(p.state, PosState::Open);
    }

    #[test]
    fn next_action_text_and_levels() {
        let p = pos();
        let l = levels(&p, &cfg());
        assert!((l.hard_stop - 0.85e-7).abs() < 1e-15 && (l.take_profits[0] - 1.2e-7).abs() < 1e-15);
        let s = next_action(&p, 1.05e-7, T0 + 10_000, &cfg());
        assert!(s.contains("Sell 40% at +20%"), "{s}");
    }

    // ---------------------------------------------------------------- structure plans (sweep-reclaim, bos-fvg, dip-reclaim)

    fn plan_run(p: &mut Position, lane: &str, secs: f64, pct: f64, trades: &[Trade]) -> Option<ExitAction> {
        let base = cfg();
        let lc = base.strategies.lane_config(lane, &base).unwrap();
        let m = Market { now_ms: T0 + (secs * 1000.0) as i64, price: p.entry_price * (1.0 + pct / 100.0), real_sol: 20.0, trades, feed_ok_since_ms: 0, migrated: false };
        evaluate(p, &m, &lc)
    }

    #[test]
    fn a_sweep_reclaim_position_sells_all_at_its_structure_stop_and_at_2r_and_not_in_between() {
        let mut p = pos();
        // stop 5% under the entry, so R is 5% and 2R is +10%
        p.plan = Some(crate::position::Plan { stop_price: p.entry_price * 0.95, final_r: 2.0, ..Default::default() });
        let t = busy(60);
        assert!(plan_run(&mut p, "sweep-reclaim", 10.0, -4.0, &t).is_none());
        assert!(plan_run(&mut p, "sweep-reclaim", 10.0, 9.0, &t).is_none());
        let a = plan_run(&mut p, "sweep-reclaim", 10.0, 10.0, &t).unwrap();
        assert!(a.sell_all && a.reason == "target-2r", "{a:?}");
        let mut q = pos();
        q.plan = p.plan.clone();
        let a = plan_run(&mut q, "sweep-reclaim", 10.0, -5.0, &t).unwrap();
        assert!(a.sell_all && a.reason == "structure-stop", "{a:?}");
        // the time stop of the lane (10 minutes) still applies
        let mut r = pos();
        r.plan = p.plan.clone();
        assert_eq!(plan_run(&mut r, "sweep-reclaim", 601.0, 3.0, &busy(10)).unwrap().reason, "max-hold");
    }

    #[test]
    fn a_bos_fvg_position_takes_half_at_2r_then_trails_under_the_last_swing_low_or_ends_at_3r() {
        let mut p = pos();
        p.plan = Some(crate::position::Plan { stop_price: p.entry_price * 0.95, half_at_r: 2.0, half_sell_pct: 50.0, final_r: 3.0, trail_candle_secs: 15, trail_candles: 2, trail_level: 0.0 });
        let t = busy(10);
        assert!(plan_run(&mut p, "bos-fvg", 5.0, 9.0, &t).is_none());
        let a = plan_run(&mut p, "bos-fvg", 5.0, 10.0, &t).unwrap();
        assert!(!a.sell_all && (a.fraction - 0.5).abs() < 1e-9 && a.tranche == Some(0) && a.reason == "take-profit-2r", "{a:?}");
        p.tranches_done = 1; // the half was sold
        // two finished 15 s candles whose lows are 1.06e-7 (+6%): the stop moves up to that low
        let mut tt: Vec<Trade> = vec![];
        for (i, pr) in [(1, 1.07e-7), (8, 1.06e-7), (16, 1.08e-7), (23, 1.065e-7)] {
            tt.push(Trade { v_sol: pr * 7.0e8, v_tokens: 7.0e8, ..tr("w", true, T0 + (i as i64) * 1000, 0.3, 20.0) });
        }
        assert!(plan_run(&mut p, "bos-fvg", 31.0, 8.0, &tt).is_none(), "above the trail level: keeps holding");
        assert!((p.plan.as_ref().unwrap().trail_level - 1.06e-7).abs() < 1e-15, "{:?}", p.plan);
        let a = plan_run(&mut p, "bos-fvg", 32.0, 5.9, &tt).unwrap();
        assert!(a.sell_all && a.reason == "swing-trail", "{a:?}");
        // the level never moves down, and the final target ends the trade at 3R (+15%)
        let mut q = pos();
        q.plan = Some(crate::position::Plan { stop_price: q.entry_price * 0.95, half_at_r: 2.0, half_sell_pct: 50.0, final_r: 3.0, ..Default::default() });
        q.tranches_done = 1;
        let a = plan_run(&mut q, "bos-fvg", 5.0, 15.0, &t).unwrap();
        assert!(a.sell_all && a.reason == "target-3r", "{a:?}");
    }

    #[test]
    fn a_plan_survives_a_database_round_trip_and_shows_on_the_chart_levels() {
        let db = crate::db::Db::open(":memory:").unwrap();
        let mut p = pos();
        p.plan = Some(crate::position::Plan { stop_price: 9.5e-8, half_at_r: 2.0, half_sell_pct: 50.0, final_r: 3.0, trail_candle_secs: 15, trail_candles: 4, trail_level: 1.0e-7 });
        p.id = db.insert_position(&p);
        db.save_position(&p);
        let back = db.load_live_positions().into_iter().next().unwrap();
        assert_eq!(back.plan, p.plan);
        let base = cfg();
        let lv = levels(&p, &base.strategies.lane_config("bos-fvg", &base).unwrap());
        assert!(lv.hard_stop >= 1.0e-7 - 1e-15, "the trailed stop is the stop line");
        assert_eq!(lv.take_profits.len(), 2);
        assert!(next_action(&p, 1.0e-7, T0, &base).contains("Structure stop"));
    }

    #[test]
    fn the_percent_lanes_use_their_time_stop_and_one_take_profit_step() {
        let base = cfg();
        // proof-momentum: sell 50% at +100%; 15 minutes old and under +15%: closed
        let lc = base.strategies.lane_config("proof-momentum", &base).unwrap();
        let t = busy(10);
        let mut p = pos();
        let m = |secs: f64, pct: f64| Market { now_ms: T0 + (secs * 1000.0) as i64, price: 1.0e-7 * (1.0 + pct / 100.0), real_sol: 20.0, trades: &t, feed_ok_since_ms: 0, migrated: false };
        let a = evaluate(&mut p, &m(100.0, 100.0), &lc).unwrap();
        assert!(!a.sell_all && (a.fraction - 0.5).abs() < 1e-9 && a.reason == "take-profit-1");
        let mut p = pos();
        assert_eq!(evaluate(&mut p, &m(901.0, 10.0), &lc).unwrap().reason, "stall");
        let mut p = pos();
        assert!(evaluate(&mut p, &m(901.0, 16.0), &lc).is_none());
        let mut p = pos();
        assert_eq!(evaluate(&mut p, &m(5.0, -30.0), &lc).unwrap().reason, "hard-stop");
        // quick-scalp: +25% sells everything, 3 minutes under +5% closes, -15% stops
        let qs = base.strategies.lane_config("quick-scalp", &base).unwrap();
        let mut p = pos();
        let a = evaluate(&mut p, &m(30.0, 25.0), &qs).unwrap();
        assert!(a.reason == "take-profit-1" && a.fraction == 1.0);
        let mut p = pos();
        assert_eq!(evaluate(&mut p, &m(181.0, 3.0), &qs).unwrap().reason, "stall");
        let mut p = pos();
        assert_eq!(evaluate(&mut p, &m(20.0, -15.0), &qs).unwrap().reason, "hard-stop");
        // attention-early: trail 25% off the high after the half is sold; 5 min under +20% closes
        let ae = base.strategies.lane_config("attention-early", &base).unwrap();
        let mut p = pos();
        p.tranches_done = 1;
        p.peak_price = p.entry_price * 3.0;
        assert_eq!(evaluate(&mut p, &m(100.0, 125.0), &ae).unwrap().reason, "trailing-stop");
        let mut p = pos();
        assert_eq!(evaluate(&mut p, &m(301.0, 10.0), &ae).unwrap().reason, "stall");
    }

    /// SPEC 6g: any sale by the creator after the entry closes the whole position, in every lane, at any time in the first 5 minutes.
    #[test]
    fn any_dev_sell_in_the_first_five_minutes_exits_every_lane() {
        let base = crate::config::Config::from_json(include_str!("../../config.json")).unwrap();
        let mut lanes: Vec<String> = base.strategies.styles();
        lanes.push("momentum".into());
        lanes.push(base.sprint.style.clone());
        lanes.push(base.entry.paper_variant.style.clone());
        assert!(lanes.len() > 15);
        for lane in lanes {
            let c = base.strategies.lane_config(&lane, &base).or_else(|| if lane == base.sprint.style { Some(base.sprint.lane_config(&base)) } else { Some(base.clone()) }).unwrap();
            assert!(c.exits.exit_on_dev_sell, "{lane} must exit on a dev sell");
            for secs in [3i64, 60, 120, 240] {
                let mut p = pos();
                let mut t = busy(300);
                // a tiny sale (0.001 SOL) by the creator
                t.push(tr("CREATOR", false, T0 + secs * 1000, 0.001, 20.0));
                let m = Market { now_ms: T0 + secs * 1000 + 1000, price: p.entry_price * 1.01, real_sol: 20.0, trades: &t, feed_ok_since_ms: 0, migrated: false };
                assert_eq!(evaluate(&mut p, &m, &c).map(|a| a.reason), Some("dev-sell".to_string()), "{lane} at {secs} s");
            }
        }
    }
}
