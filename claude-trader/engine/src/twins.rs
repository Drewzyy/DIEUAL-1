//! Exit twins (paper only). When a paper lane opens a position, the same entry is also followed by a few "what if" exits on the very
//! same coin and entry price: the lane's own exit, a 25% trail, a fixed take-profit ladder, 50% out at 2x then a trail, a plain time exit
//! and (when `learning.labExtraExitSets` is on) the three research exits. Each twin runs the REAL exit engine (`exits::evaluate_r`) on a
//! copy of the position, sells into the same curve with the same percent and fixed fees, and so answers "which exit would have done
//! better on exactly this trade". Twins never touch the balance, the top bar, the lane totals or the risk limits.
//!
//! Cost: no extra network calls (they reuse the price, curve and trades the real position's loop already has), pure arithmetic once a
//! second per open position, at most `MAX_TWINS` per position, and nothing is written to SQLite until the real position closes (one
//! transaction, a handful of small rows). The table is pruned by age and by row count.
//!
//! A twin still open when the real position closes is sold there at the current price and marked `truncated`; the table shows how many
//! rows of each exit were cut short, because that cut favours exits that act early.

use crate::backtest::ExitSet;
use crate::config::Config;
use crate::curve::{Curve, FeeBreakdown, FeeModel};
use crate::exits::{self, ExitAction, Market};
use crate::leaderboard::{self, Point};
use crate::position::{PosState, Position, StageSell};
use crate::pump::Trade;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::Arc;

/// Most twins one position carries.
pub const MAX_TWINS: usize = 8;
/// Twins look at the market at most this often.
pub const EVAL_EVERY_MS: i64 = 1000;
/// Rows kept in SQLite (the newest), and how old they may get.
pub const KEEP_ROWS: i64 = 60_000;
pub const KEEP_DAYS: i64 = 30;
/// A group needs this many closed twins before it can be called best.
pub const MIN_TRADES: u32 = 20;
/// The "time exit" twin sells after this many seconds.
pub const TIME_EXIT_SECS: u32 = 180;
/// Newest rows per (lane, exit) used for the table, and bootstrap resamples (kept small: the table is read on demand on a laptop).
const TABLE_ROWS_PER_GROUP: usize = 400;
const TABLE_RESAMPLES: u32 = 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Variant {
    Own,
    Trail25,
    Ladder,
    HalfAt2x,
    TimeExit,
    StaleCut,
    DecayTrail,
    VolumeDry,
}

impl Variant {
    pub fn key(&self) -> &'static str {
        match self {
            Variant::Own => "own",
            Variant::Trail25 => "trail25",
            Variant::Ladder => "ladder",
            Variant::HalfAt2x => "half2x",
            Variant::TimeExit => "time",
            Variant::StaleCut => "stale",
            Variant::DecayTrail => "decay",
            Variant::VolumeDry => "volumedry",
        }
    }

    pub fn from_key(k: &str) -> Option<Variant> {
        [Variant::Own, Variant::Trail25, Variant::Ladder, Variant::HalfAt2x, Variant::TimeExit, Variant::StaleCut, Variant::DecayTrail, Variant::VolumeDry].into_iter().find(|v| v.key() == k)
    }

    pub fn label(&self) -> String {
        match self {
            Variant::Own => "The lane's own exit".into(),
            Variant::Trail25 => ExitSet::TrailOnly.label().into(),
            Variant::Ladder => ExitSet::Ladder.label().into(),
            Variant::HalfAt2x => ExitSet::HalfAt2xThenTrail.label().into(),
            Variant::TimeExit => format!("Sell after {} min", TIME_EXIT_SECS / 60),
            Variant::StaleCut => ExitSet::StaleCut.label().into(),
            Variant::DecayTrail => ExitSet::DecayTrail.label().into(),
            Variant::VolumeDry => ExitSet::VolumeDry.label().into(),
        }
    }

    /// The variants that run: the five shipped ones, plus the research exits when they are switched on. Never more than `MAX_TWINS`.
    pub fn all(extra: bool) -> Vec<Variant> {
        let mut v = vec![Variant::Own, Variant::Trail25, Variant::Ladder, Variant::HalfAt2x, Variant::TimeExit];
        if extra {
            v.extend([Variant::StaleCut, Variant::DecayTrail, Variant::VolumeDry]);
        }
        v.truncate(MAX_TWINS);
        v
    }

    /// The config this variant exits with: the lane's own config with the exit rules of the set put on.
    pub fn config_for(&self, lane_cfg: &Config) -> Config {
        let mut c = lane_cfg.clone();
        match self {
            Variant::Own => {}
            Variant::Trail25 => ExitSet::TrailOnly.apply(&mut c.exits),
            Variant::Ladder => ExitSet::Ladder.apply(&mut c.exits),
            Variant::HalfAt2x => ExitSet::HalfAt2xThenTrail.apply(&mut c.exits),
            Variant::TimeExit => {
                ExitSet::TrailOnly.apply(&mut c.exits);
                c.exits.trailing_stop_pct = 100.0; // no trail: only the -30% stop and the clock
                c.exits.max_hold_seconds = TIME_EXIT_SECS;
            }
            Variant::StaleCut => ExitSet::StaleCut.apply(&mut c.exits),
            Variant::DecayTrail => ExitSet::DecayTrail.apply(&mut c.exits),
            Variant::VolumeDry => ExitSet::VolumeDry.apply(&mut c.exits),
        }
        c
    }
}

struct Twin {
    variant: Variant,
    pos: Position,
    cfg: Arc<Config>,
    truncated: bool,
    /// A sell this twin decided on and that has not filled yet (the same delay and slippage cap as a paper sell).
    pending: Option<Pending>,
}

struct Pending {
    action: ExitAction,
    quoted_price: f64,
    ready_ms: i64,
}

/// One finished twin, ready for SQLite.
#[derive(Debug, Clone, PartialEq)]
pub struct TwinRow {
    pub pos_id: i64,
    pub lane: String,
    pub mint: String,
    pub variant: String,
    pub entry_ms: i64,
    pub exit_ms: i64,
    pub size_sol: f64,
    pub pnl_sol: f64,
    pub ret: f64,
    pub reason: String,
    pub truncated: bool,
}

/// All the twins of one real position.
pub struct TwinSet {
    pub pos_id: i64,
    pub lane: String,
    mint: String,
    entry_ms: i64,
    twins: Vec<Twin>,
    last_eval_ms: i64,
}

impl TwinSet {
    /// Start the twins from a position that has just been filled. `lane_cfg` is the config the lane trades with.
    pub fn new(real: &Position, lane_cfg: &Config) -> TwinSet {
        let extra = lane_cfg.learning.lab_extra_exit_sets;
        let mut twins = vec![];
        for v in Variant::all(extra) {
            if v == Variant::Own && lane_cfg.exits.reserve_stops.is_some() {
                continue; // the sprint lane's SOL-reserve stops need the live reserve peak; its own exit is the real trade itself
            }
            twins.push(Twin { variant: v, pos: real.clone(), cfg: Arc::new(v.config_for(lane_cfg)), truncated: false, pending: None });
        }
        TwinSet { pos_id: real.id, lane: real.lane.clone(), mint: real.mint.clone(), entry_ms: real.entry_ms, twins, last_eval_ms: real.entry_ms }
    }

    pub fn len(&self) -> usize {
        self.twins.len()
    }

    pub fn open_count(&self) -> usize {
        self.twins.iter().filter(|t| t.pos.state != PosState::Closed).count()
    }

    /// Look at the market (at most once per `EVAL_EVERY_MS`) and let every open twin decide. No I/O.
    #[allow(clippy::too_many_arguments)]
    pub fn tick(&mut self, now_ms: i64, curve: Option<&Curve>, trades: &[Trade], feed_ok_since_ms: i64, migrated: bool, fees: &FeeModel) {
        if now_ms - self.last_eval_ms < EVAL_EVERY_MS || self.open_count() == 0 {
            return;
        }
        let Some(curve) = curve else { return };
        self.last_eval_ms = now_ms;
        for t in self.twins.iter_mut().filter(|t| t.pos.state == PosState::Open) {
            let rem = t.pos.tokens_remaining;
            if rem <= 0.0 {
                continue;
            }
            let held = curve.with_held(rem);
            if let Some(p) = &t.pending {
                if now_ms < p.ready_ms {
                    continue;
                }
                let qty = sell_qty(&t.pos, &p.action);
                let gross = held.sell(qty).0;
                let slip = (1.0 - gross / (p.quoted_price * qty)) * 100.0;
                if slip > t.cfg.paper_fill.slippage_cap_pct {
                    // reverts on chain: fees paid, and it is quoted again at this price
                    let failed = fees.failed_tx_fees(fees.priority_sol);
                    if t.pos.begin_sell().is_ok() {
                        let _ = t.pos.end_sell(None, &failed, now_ms, &p.action.reason);
                    }
                    let quoted_price = held.price();
                    let ready_ms = now_ms + delay_ms(&t.cfg);
                    if let Some(p) = t.pending.as_mut() {
                        p.quoted_price = quoted_price;
                        p.ready_ms = ready_ms;
                    }
                } else if let Some(p) = t.pending.take() {
                    sell(&mut t.pos, &p.action, &held, now_ms, fees);
                }
                continue;
            }
            let price = held.sell(rem).0 / rem;
            if price <= 0.0 || !price.is_finite() {
                continue;
            }
            let m = Market { now_ms, price, real_sol: curve.real_sol, trades, feed_ok_since_ms, migrated };
            if let Some(a) = exits::evaluate_r(&mut t.pos, &m, &t.cfg, None) {
                let delay = delay_ms(&t.cfg);
                if delay == 0 {
                    sell(&mut t.pos, &a, &held, now_ms, fees);
                } else {
                    t.pending = Some(Pending { action: a, quoted_price: held.price(), ready_ms: now_ms + delay });
                }
            }
        }
    }

    /// The real position closed: sell every twin that is still open at the current price (marked truncated) and return every row.
    pub fn finish(mut self, now_ms: i64, curve: Option<&Curve>, fees: &FeeModel) -> Vec<TwinRow> {
        let mut rows = vec![];
        for t in self.twins.iter_mut() {
            // a sell this twin had already decided on goes out on its own account, not as cut short
            if let Some(p) = t.pending.take() {
                if let Some(c) = curve {
                    let held = c.with_held(t.pos.tokens_remaining);
                    sell(&mut t.pos, &p.action, &held, now_ms, fees);
                }
            }
            if t.pos.state != PosState::Closed {
                t.truncated = true;
                let last = t.pos.last_price;
                let c = curve.map(|c| c.with_held(t.pos.tokens_remaining)).unwrap_or_else(|| flat_curve(last, t.pos.tokens_remaining));
                if t.pos.state == PosState::Open {
                    sell(&mut t.pos, &ExitAction::all("real-closed"), &c, now_ms, fees);
                } else {
                    t.pos.force_close(now_ms, "real-closed");
                }
            }
            let p = &t.pos;
            rows.push(TwinRow {
                pos_id: self.pos_id,
                lane: self.lane.clone(),
                mint: self.mint.clone(),
                variant: t.variant.key().to_string(),
                entry_ms: self.entry_ms,
                exit_ms: p.exit_ms.unwrap_or(now_ms),
                size_sol: p.size_sol,
                pnl_sol: p.pnl_sol,
                ret: if p.size_sol > 0.0 { p.pnl_sol / p.size_sol } else { 0.0 },
                reason: p.exit_reason.clone(),
                truncated: t.truncated,
            });
        }
        rows
    }
}

/// Tokens one exit action sells.
fn sell_qty(pos: &Position, a: &ExitAction) -> f64 {
    let rem = pos.tokens_remaining;
    let qty = if a.sell_all { rem } else if a.of_remaining { rem * a.fraction } else { (pos.tokens_initial * a.fraction).min(rem) };
    if rem - qty < pos.tokens_initial * 1e-6 { rem } else { qty }
}

/// The middle of the paper fill delay range.
fn delay_ms(cfg: &Config) -> i64 {
    (cfg.paper_fill.delay_ms_min as i64 + cfg.paper_fill.delay_ms_max as i64) / 2
}

/// A curve with no price impact worth speaking of at the given price, for a twin closed when no curve is known (a migrated coin).
fn flat_curve(price: f64, tokens: f64) -> Curve {
    let big = (tokens.max(1.0)) * 1e9;
    Curve { v_sol: price.max(1e-18) * big, v_tokens: big, real_sol: 0.0 }
}

/// Sell part or all of a twin into the curve with the same fees the real fills pay, using the position's own bookkeeping.
fn sell(pos: &mut Position, a: &ExitAction, curve: &Curve, now_ms: i64, fees: &FeeModel) {
    let rem = pos.tokens_remaining;
    if rem <= 0.0 || pos.begin_sell().is_err() {
        return;
    }
    let qty = sell_qty(pos, a);
    let gross = curve.sell(qty).0;
    let f = fees.trade_fees(gross, fees.priority_sol);
    let net = gross - f.total();
    let stage = StageSell { ts: now_ms, reason: a.reason.clone(), tokens: qty, price: if qty > 0.0 { gross / qty } else { 0.0 }, gross_sol: gross, net_sol: net, fees_sol: f.total() };
    let _ = pos.end_sell(Some((stage, f)), &FeeBreakdown::default(), now_ms, &a.reason);
    if pos.state != PosState::Closed {
        if let Some(t) = a.tranche {
            pos.tranches_done = t as u32 + 1;
        }
        if a.taper {
            pos.taper_done = true;
        }
    }
}

// ---------------------------------------------------------------- the table

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct TwinLine {
    /// A lane name, or "all" for every lane together.
    pub lane: String,
    pub variant: String,
    pub label: String,
    pub trades: u32,
    pub win_rate_pct: f64,
    /// Mean net P/L per trade in SOL, after every fee.
    pub avg_pnl_sol: f64,
    /// Mean net return per trade, percent of the trade size, with its 95% bootstrap range.
    pub mean_ret_pct: f64,
    pub ci_low_pct: Option<f64>,
    pub ci_high_pct: Option<f64>,
    /// Trades of this exit that were sold early because the real position closed first.
    pub cut_short: u32,
    /// The best exit of its lane (highest mean return, at least `MIN_TRADES` trades).
    pub best: bool,
    /// Compared trade by trade with the lane's own exit, it is ahead by more than luck explains, after counting how many
    /// exits were compared.
    pub clearly_better: bool,
    /// Trades where this exit and the lane's own exit were both followed.
    pub pairs: u32,
    /// Mean of (this exit minus the own exit) per trade, percent of the trade size, with its 95% range (coins drawn whole).
    pub diff_pct: Option<f64>,
    pub diff_low_pct: Option<f64>,
    pub diff_high_pct: Option<f64>,
    /// The same difference only over trades where this exit finished on its own, and only over those cut short.
    pub full_pairs: u32,
    pub full_diff_pct: Option<f64>,
    pub cut_pairs: u32,
    pub cut_diff_pct: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct TwinTable {
    pub lines: Vec<TwinLine>,
    pub min_trades: u32,
    pub note: String,
}

pub const NOTE: &str = "Same trade, different exits. Every trade a paper lane opened was also followed with the other exits below, on the same coin and entry price, using the same fees. These are what-if numbers: nothing was bought or sold for them and they never touch your balance. Exits that were still open when the real trade ended were sold at that moment (shown as cut short). Each exit is compared trade by trade with the lane's own exit, and with many exits compared, a lead only counts as clear when luck is unlikely to explain it.";

/// Share of false finds accepted among all the exits compared at once.
const FDR: f64 = 0.05;

/// Paired (same position) comparison of each lane's alternative exits with its own exit. `rows` are all twin rows of the window.
fn compare(lines: &mut [TwinLine], rows: &[TwinRow]) {
    let own: std::collections::HashMap<i64, f64> = rows.iter().filter(|r| r.variant == "own").map(|r| (r.pos_id, r.ret)).collect();
    // (line index, p value) of every exit with enough pairs to be tested: the family for the correction
    let mut tested: Vec<(usize, f64)> = vec![];
    for (i, l) in lines.iter_mut().enumerate() {
        if l.variant == "own" {
            continue;
        }
        let mut d: Vec<(i64, &str, f64, bool)> = rows
            .iter()
            .filter(|r| r.variant == l.variant && (l.lane == "all" || r.lane == l.lane))
            .filter_map(|r| own.get(&r.pos_id).map(|o| (r.exit_ms, r.mint.as_str(), r.ret - o, r.truncated)))
            .collect();
        d.sort_by_key(|x| x.0);
        let d = &d[d.len().saturating_sub(TABLE_ROWS_PER_GROUP)..];
        if d.is_empty() {
            continue;
        }
        let avg = |cut: bool| {
            let v: Vec<f64> = d.iter().filter(|x| x.3 == cut).map(|x| x.2).collect();
            (v.len() as u32, (!v.is_empty()).then(|| crate::stats::mean(&v) * 100.0))
        };
        (l.full_pairs, l.full_diff_pct) = avg(false);
        (l.cut_pairs, l.cut_diff_pct) = avg(true);
        let by_coin: Vec<(&str, f64)> = d.iter().map(|x| (x.1, x.2)).collect();
        l.pairs = d.len() as u32;
        l.diff_pct = Some(crate::stats::mean(&by_coin.iter().map(|x| x.1).collect::<Vec<_>>()) * 100.0);
        if let Some((_, lo, hi)) = crate::stats::cluster_bootstrap_mean_ci(&by_coin, TABLE_RESAMPLES, 0x7A1 ^ d.len() as u64) {
            l.diff_low_pct = Some(lo * 100.0);
            l.diff_high_pct = Some(hi * 100.0);
        }
        if l.pairs >= MIN_TRADES {
            if let Some(p) = crate::stats::cluster_t_p(&by_coin) {
                tested.push((i, p));
            }
        }
    }
    // the pooled "all lanes" rows are their own family, so they neither help nor hurt a lane's claim
    for pooled in [false, true] {
        let fam: Vec<(usize, f64)> = tested.iter().copied().filter(|(i, _)| (lines[*i].lane == "all") == pooled).collect();
        let pass = crate::stats::benjamini_hochberg(&fam.iter().map(|x| x.1).collect::<Vec<_>>(), FDR);
        for ((i, _), ok) in fam.into_iter().zip(pass) {
            let l = &mut lines[i];
            // trades where the exit finished by itself must not point the other way
            l.clearly_better = ok && l.diff_low_pct.is_some_and(|lo| lo > 0.0) && l.full_diff_pct.is_some_and(|d| d > 0.0);
        }
    }
}

/// Build the table from the stored twin rows of the last 14 days. Lanes with fewer than `MIN_TRADES` per exit still show their numbers.
pub fn table(db: &crate::db::Db, now_ms: i64) -> TwinTable {
    let rows = db.twin_rows_since(now_ms - 14 * 86_400_000);
    let mut groups: BTreeMap<(String, Variant), Vec<(Point, bool)>> = BTreeMap::new();
    for r in &rows {
        let Some(v) = Variant::from_key(&r.variant) else { continue };
        let p = Point { ts: r.exit_ms, pnl_sol: r.pnl_sol, ret: r.ret };
        groups.entry((r.lane.clone(), v)).or_default().push((p, r.truncated));
        groups.entry(("all".to_string(), v)).or_default().push((p, r.truncated));
    }
    let mut lines: Vec<TwinLine> = vec![];
    for ((lane, v), mut pts) in groups {
        pts.sort_by_key(|(p, _)| p.ts);
        let skip = pts.len().saturating_sub(TABLE_ROWS_PER_GROUP);
        let pts = &pts[skip..];
        let points: Vec<Point> = pts.iter().map(|(p, _)| *p).collect();
        let b = leaderboard::board(&points, MIN_TRADES, TABLE_RESAMPLES);
        lines.push(TwinLine {
            lane,
            variant: v.key().into(),
            label: v.label(),
            trades: b.trades,
            win_rate_pct: b.win_rate_pct,
            avg_pnl_sol: b.avg_pnl_sol,
            mean_ret_pct: b.mean_ret_pct,
            ci_low_pct: b.ci_low_pct,
            ci_high_pct: b.ci_high_pct,
            cut_short: pts.iter().filter(|(_, t)| *t).count() as u32,
            ..Default::default()
        });
    }
    compare(&mut lines, &rows);
    // the best exit of each lane: one that clearly beats the own exit if there is one (the largest paired gain), else the highest average
    let lanes: Vec<String> = lines.iter().map(|l| l.lane.clone()).collect::<std::collections::BTreeSet<_>>().into_iter().collect();
    for lane in lanes {
        let of_lane = || lines.iter().enumerate().filter(|(_, l)| l.lane == lane && l.trades >= MIN_TRADES);
        let clear = of_lane().filter(|(_, l)| l.clearly_better).max_by(|a, b| a.1.diff_pct.unwrap_or(0.0).total_cmp(&b.1.diff_pct.unwrap_or(0.0))).map(|(i, _)| i);
        let best = clear.or_else(|| of_lane().max_by(|a, b| a.1.mean_ret_pct.total_cmp(&b.1.mean_ret_pct)).map(|(i, _)| i));
        if let Some(i) = best {
            lines[i].best = true;
        }
    }
    TwinTable { lines, min_trades: MIN_TRADES, note: NOTE.into() }
}

/// Plain sentences for the learning notes: for each lane with enough twins, which exit did best and whether it clearly beats the lane's own.
pub fn lessons(t: &TwinTable) -> Vec<(String, String)> {
    let mut out = vec![];
    for l in t.lines.iter().filter(|l| l.best && l.lane != "all") {
        let own = t.lines.iter().find(|o| o.lane == l.lane && o.variant == "own");
        let text = if l.variant == "own" {
            format!("Lane {}: its own exit is the best of the exits tried on the same trades ({:+.1}% per trade after fees, {} trades).", l.lane, l.mean_ret_pct, l.trades)
        } else {
            let own_txt = own.map(|o| format!("{:+.1}% for its own exit", o.mean_ret_pct)).unwrap_or_else(|| "no result for its own exit yet".into());
            let sure = if l.clearly_better { "Clearly better on the same trades" } else { "Not yet clearly better: it could be luck" };
            format!("Lane {}: the exit \"{}\" averaged {:+.1}% per trade after fees over {} trades, against {}. {sure}. This is advice only; nothing was changed.", l.lane, l.label, l.mean_ret_pct, l.trades, own_txt)
        };
        out.push((l.lane.clone(), text));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Db;

    fn cfg() -> Config {
        Config::from_json(include_str!("../../config.json")).unwrap()
    }

    fn fees() -> FeeModel {
        FeeModel::from_config(&cfg())
    }

    fn real(curve: &Curve, size: f64) -> Position {
        let mut p = Position::new_buying("quick-scalp", "MINT", "TST", "CR", "CV", size, 1_000, 150.0);
        p.id = 7;
        let (tokens, _) = tokens_for(curve, size);
        let entry = size / tokens;
        let f = fees().trade_fees(size, fees().priority_sol);
        p.fill_buy(entry, tokens, 0.0, &f, 0.0).unwrap();
        p
    }

    fn tokens_for(c: &Curve, sol: f64) -> (f64, Curve) {
        let k = c.v_sol * c.v_tokens;
        let new_sol = c.v_sol + sol;
        let new_tokens = k / new_sol;
        (c.v_tokens - new_tokens, Curve { v_sol: new_sol, v_tokens: new_tokens, real_sol: c.real_sol + sol })
    }

    fn start() -> Curve {
        Curve { v_sol: 30.0, v_tokens: 1_073_000_000.0, real_sol: 5.0 }
    }

    /// A curve whose price is `mult` times the start price (same token reserve, scaled SOL).
    fn scaled(c: &Curve, mult: f64) -> Curve {
        Curve { v_sol: c.v_sol * mult, v_tokens: c.v_tokens, real_sol: c.real_sol }
    }

    #[test]
    fn five_exits_run_and_the_research_exits_only_when_switched_on() {
        let mut c = cfg();
        let p = real(&start(), 0.1);
        assert_eq!(TwinSet::new(&p, &c).len(), 5);
        c.learning.lab_extra_exit_sets = true;
        assert_eq!(TwinSet::new(&p, &c).len(), 8);
        assert!(TwinSet::new(&p, &c).len() <= MAX_TWINS);
    }

    #[test]
    fn a_big_pump_then_a_fall_pays_each_exit_differently_and_always_after_fees() {
        let c = cfg();
        let s = start();
        let p = real(&s, 0.1);
        let mut set = TwinSet::new(&p, &c);
        let f = fees();
        // 3x in two seconds, then back down to 1.2x
        set.tick(3_000, Some(&scaled(&s, 3.0)), &[], 0, false, &f);
        set.tick(6_000, Some(&scaled(&s, 3.0)), &[], 0, false, &f);
        set.tick(9_000, Some(&scaled(&s, 2.0)), &[], 0, false, &f);
        set.tick(10_000, Some(&scaled(&s, 2.0)), &[], 0, false, &f); // the fill, a moment after the decision
        set.tick(12_000, Some(&scaled(&s, 1.2)), &[], 0, false, &f);
        let rows = set.finish(13_000, Some(&scaled(&s, 1.2)), &f);
        assert_eq!(rows.len(), 5);
        let get = |k: &str| rows.iter().find(|r| r.variant == k).unwrap();
        // the 25% trail sold on the way down from 3x (well above where the price ended) and beat holding to the end
        assert!(get("trail25").pnl_sol > get("time").pnl_sol, "{rows:?}");
        assert!(!get("trail25").truncated);
    }

    #[test]
    fn a_flat_coin_costs_the_fees_and_exits_still_open_are_cut_short_at_the_real_close() {
        let c = cfg();
        let s = start();
        let p = real(&s, 0.1);
        let set = TwinSet::new(&p, &c);
        let rows = set.finish(2_000, Some(&s), &fees());
        assert_eq!(rows.len(), 5);
        assert!(rows.iter().all(|r| r.truncated && r.pnl_sol < 0.0), "{rows:?}");
        // about the break-even cost: fees plus a little curve impact, never a gain
        assert!(rows.iter().all(|r| r.pnl_sol > -0.05));
    }

    #[test]
    fn twins_look_at_the_market_once_a_second_and_never_when_there_is_no_curve() {
        let c = cfg();
        let s = start();
        let p = real(&s, 0.1);
        let mut set = TwinSet::new(&p, &c);
        let f = fees();
        // a crash that the stop would sell, but too soon after the last look
        set.tick(1_500, Some(&scaled(&s, 0.3)), &[], 0, false, &f);
        assert_eq!(set.open_count(), 5, "under a second since the start: nothing evaluated");
        set.tick(5_000, None, &[], 0, false, &f);
        assert_eq!(set.open_count(), 5, "no curve, no look");
        set.tick(6_000, Some(&scaled(&s, 0.3)), &[], 0, false, &f);
        assert_eq!(set.open_count(), 5, "decided, not filled yet: the sell takes a moment");
        set.tick(7_000, Some(&scaled(&s, 0.3)), &[], 0, false, &f);
        assert_eq!(set.open_count(), 0, "the -30% stop sold every twin");
    }

    #[test]
    fn a_twin_sell_reverts_when_the_price_falls_past_the_cap_before_it_fills() {
        let c = cfg();
        let s = start();
        let p = real(&s, 0.1);
        let mut set = TwinSet::new(&p, &c);
        let f = fees();
        set.tick(3_000, Some(&scaled(&s, 0.6)), &[], 0, false, &f); // the stop decides here
        set.tick(5_000, Some(&scaled(&s, 0.3)), &[], 0, false, &f); // halved again before the fill
        assert_eq!(set.open_count(), 5, "over the slippage cap: reverted, still held");
        set.tick(7_000, Some(&scaled(&s, 0.3)), &[], 0, false, &f);
        assert_eq!(set.open_count(), 0, "the retry at the new price fills");
    }

    #[test]
    fn a_flat_coin_round_trip_costs_the_fees_and_nothing_else() {
        let c = cfg();
        let s = start();
        let p = real(&s, 0.25);
        let rows = TwinSet::new(&p, &c).finish(2_000, Some(&s), &fees());
        // the whole 0.25 comes back before the sell fees; this test's helper puts all of `size` into the curve
        let f = fees();
        let fixed = f.base_tx_sol + f.priority_sol + f.jito_sol;
        let expect = -(0.25 * f.pct_per_side() / 100.0 + 2.0 * fixed);
        assert!((rows[0].pnl_sol - expect).abs() < 1e-9, "{} vs {expect}", rows[0].pnl_sol);
    }

    #[test]
    fn the_table_ranks_exits_per_lane_marks_the_best_and_counts_cut_short_rows() {
        let db = Db::open(":memory:").unwrap();
        let now = 100 * 86_400_000i64;
        let mut rows = vec![];
        for i in 0..40i64 {
            for (v, ret) in [("own", -0.02), ("trail25", 0.05), ("ladder", 0.01)] {
                // small differences between trades so the bootstrap range is not a single point
                let r = ret + (i % 5) as f64 * 0.001;
                rows.push(TwinRow { pos_id: i, lane: "quick-scalp".into(), mint: format!("M{i}"), variant: v.to_string(), entry_ms: now - 1_000 - i, exit_ms: now - i, size_sol: 0.1, pnl_sol: r * 0.1, ret: r, reason: "x".into(), truncated: v == "ladder" && i < 3 });
            }
        }
        db.insert_twin_rows(&rows);
        let t = table(&db, now);
        let best: Vec<&TwinLine> = t.lines.iter().filter(|l| l.best && l.lane == "quick-scalp").collect();
        assert_eq!(best.len(), 1);
        assert_eq!(best[0].variant, "trail25");
        assert!(!best[0].clearly_better, "the same gap on every trade varies not at all: no claim");
        let ladder = t.lines.iter().find(|l| l.lane == "quick-scalp" && l.variant == "ladder").unwrap();
        assert_eq!((ladder.trades, ladder.cut_short), (40, 3));
        assert!(t.lines.iter().any(|l| l.lane == "all"));
        let notes = lessons(&t);
        assert_eq!(notes.len(), 1);
        assert!(notes[0].1.contains("advice only"), "{}", notes[0].1);
    }

    #[test]
    fn exits_are_compared_on_the_same_trades_and_cut_short_ones_are_shown_apart() {
        let db = Db::open(":memory:").unwrap();
        let now = 100 * 86_400_000i64;
        let mut rows = vec![];
        for i in 0..40i64 {
            // coin to coin swings far larger than the gap between the exits
            let base = if i % 2 == 0 { 0.60 } else { -0.30 } + (i % 7) as f64 * 0.01;
            // ladder is ahead only where it was cut short
            let ladder_cut = i < 20;
            for (v, ret, cut) in [("own", base, false), ("trail25", base + 0.02 + (i % 3) as f64 * 0.005, false), ("ladder", base + if ladder_cut { 0.10 } else { -0.01 } + (i % 3) as f64 * 0.002, ladder_cut)] {
                rows.push(TwinRow { pos_id: i, lane: "quick-scalp".into(), mint: format!("M{i}"), variant: v.into(), entry_ms: now - 1_000 - i, exit_ms: now - i, size_sol: 0.1, pnl_sol: ret * 0.1, ret, reason: "x".into(), truncated: cut });
            }
        }
        db.insert_twin_rows(&rows);
        let t = table(&db, now);
        let get = |v: &str| t.lines.iter().find(|l| l.lane == "quick-scalp" && l.variant == v).unwrap().clone();
        let trail = get("trail25");
        assert!(trail.clearly_better, "a small steady gain is found despite the noise: {trail:?}");
        assert!(trail.ci_low_pct.unwrap() < get("own").mean_ret_pct, "the two separate ranges overlap completely");
        let ladder = get("ladder");
        assert!(ladder.diff_pct.unwrap() > 2.0 && ladder.cut_diff_pct.unwrap() > 9.0 && ladder.full_diff_pct.unwrap() < 0.0, "{ladder:?}");
        assert!(!ladder.clearly_better, "its lead is only in the cut short trades");
        assert_eq!((ladder.pairs, ladder.full_pairs, ladder.cut_pairs), (40, 20, 20));
    }

    #[test]
    fn the_stored_rows_are_pruned_by_age_and_by_count() {
        let db = Db::open(":memory:").unwrap();
        let now = 100 * 86_400_000i64;
        let mk = |i: i64, exit: i64| TwinRow { pos_id: i, lane: "l".into(), mint: "m".into(), variant: "own".to_string(), entry_ms: exit - 10, exit_ms: exit, size_sol: 0.1, pnl_sol: 0.0, ret: 0.0, reason: "x".into(), truncated: false };
        db.insert_twin_rows(&[mk(1, now - 40 * 86_400_000), mk(2, now - 1_000), mk(3, now - 500)]);
        assert_eq!(db.prune_twins(now, KEEP_DAYS, KEEP_ROWS), 1, "the 40 day old row goes");
        assert_eq!(db.twin_rows_since(0).len(), 2);
        assert_eq!(db.prune_twins(now, KEEP_DAYS, 1), 1, "over the row cap: the oldest goes");
        assert_eq!(db.twin_rows_since(0).len(), 1);
    }
}
