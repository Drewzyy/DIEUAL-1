//! The stock paper engine without any network: it is fed quotes, bars and news, and it opens and closes simulated positions.
//! Every lane sees the same snapshot of the same symbol, so one setup can be taken by several lanes at once (each with its own virtual
//! position) and compared. Exit twins replay the same entry with other exit rules. Nothing here sends an order anywhere.

use super::calendar::{self, Calendar, Date, Session};
use super::extended::{self, XSnap};
use super::indicators::{self as ind, Bar, Vwap};
use super::lanes::{self, NewsInfo, Signal, Snap, LANES};
use super::ledger::{self, close_trade, AccountKind, Cash, ClosedTrade, ExitReason, Fill, Position, Quote};
use super::news::{self, Scored, OUTCOME_MINUTES};
use super::alpaca::NewsItem;
use super::matcher::Vote;
use super::scanner;
use super::settings::{self, Settings, REVIEW_TARGET};
use super::view::*;
use crate::db::Db;
use rusqlite::params;
use std::collections::{BTreeMap, HashSet, VecDeque};
use std::sync::Arc;

const MAX_BARS: usize = 420;
/// How many recent one-minute bars of a held symbol go to the dashboard chart.
const VIEW_BARS: usize = 90;
const MAX_TWINS: usize = 200;
const MAX_NEWS: usize = 40;
const MAX_PENDING: usize = 100;
const MAX_RETURNS: usize = 1000;
const CASH_KEY: &str = "stocks.cash";
const REVIEW_NOTE_EVERY: u32 = 25;

#[derive(Default)]
struct Sym {
    bars: VecDeque<Bar>,
    vwap: Vwap,
    quote: Option<Quote>,
    daily: Vec<Bar>,
    profile: Vec<f64>,
    cum_vol: f64,
    day_high: f64,
    pre: Option<(f64, f64)>,
    news: Option<(Scored, i64)>,
    gapper: bool,
    in_play: bool,
    /// Bars of the current extended session (pre-market from 4:00, or after hours from the close). Never mixed with the regular bars.
    ext_bars: VecDeque<Bar>,
    ext_vwap: Vwap,
    /// Which extended session `ext_bars` belongs to: Some(true) after hours, Some(false) pre-market.
    ext_post: Option<bool>,
}

#[derive(Default, Clone)]
struct LaneAcc {
    n: u32,
    wins: u32,
    pnl: f64,
    today: f64,
    returns: VecDeque<f64>,
    /// (return, slippage charged on both sides) of the trades that recorded it, newest last.
    slips: VecDeque<(f64, Option<f64>)>,
}

impl LaneAcc {
    fn add_result(&mut self, ret: f64, slip: Option<f64>) {
        self.returns.push_back(ret);
        self.slips.push_back((ret, slip));
        if self.returns.len() > MAX_RETURNS {
            self.returns.pop_front();
            self.slips.pop_front();
        }
    }
}

struct Twin {
    parent: i64,
    exit: &'static str,
    pos: Position,
}

struct Pending {
    id: String,
    sym: String,
    t0: i64,
    px0: f64,
    ret: [Option<f64>; 3],
}

/// What the runtime tells the view about the connection.
#[derive(Default, Clone)]
pub struct ViewCtx {
    pub connected: bool,
    pub status: String,
    pub keys_saved: bool,
    pub email_saved: bool,
    pub finnhub_saved: bool,
    pub crypto_enabled: bool,
    pub reviewed: u32,
    pub mem: MemBrief,
}

pub struct Core {
    pub settings: Settings,
    pub cal: Calendar,
    db: Option<Arc<Db>>,
    cash: Cash,
    syms: BTreeMap<String, Sym>,
    positions: Vec<Position>,
    twins: Vec<Twin>,
    twin_stats: BTreeMap<(String, String), (u32, f64)>,
    acc: BTreeMap<String, LaneAcc>,
    recent: VecDeque<ClosedTrade>,
    entered: HashSet<(String, String)>,
    swing_checked: HashSet<i64>,
    news: VecDeque<NewsView>,
    seen_news: VecDeque<String>,
    pending: Vec<Pending>,
    day: Date,
    day_pnl: f64,
    day_start_equity: f64,
    trades_today: u32,
    trades_total: u32,
    killed: bool,
    next_id: i64,
    cash_saved_ms: i64,
    pub notes: Vec<String>,
    /// The pattern memory's latest vote per symbol, and whether votes change trades (only after the walk forward check passed).
    votes: BTreeMap<String, Vote>,
    vote_active: bool,
    log_closed: bool,
    closed_log: Vec<(ClosedTrade, String)>,
    /// Fresh earnings and guidance headlines about mega cap companies: (company, score, time). They move SPY and QQQ after the close.
    mega_earn: Vec<(String, f64, i64)>,
}

fn feature_num(json: &str, key: &str) -> Option<f64> {
    serde_json::from_str::<serde_json::Value>(json).ok()?.get(key)?.as_f64()
}

fn fnum(x: f64) -> f64 {
    (x * 10_000.0).round() / 10_000.0
}

impl Core {
    pub fn new(settings: Settings, db: Option<Arc<Db>>, now: i64) -> Core {
        let day = calendar::to_et(now).date;
        let cash = db.as_ref().and_then(|d| d.kv_get(CASH_KEY)).and_then(|j| serde_json::from_str::<Cash>(&j).ok()).filter(|c| c.kind == settings.account).unwrap_or_else(|| Cash::new(settings.start_cash, settings.account));
        let mut c = Core { cash, settings, cal: Calendar::default(), db, syms: BTreeMap::new(), positions: vec![], twins: vec![], twin_stats: BTreeMap::new(), acc: BTreeMap::new(), recent: VecDeque::new(), entered: HashSet::new(), swing_checked: HashSet::new(), news: VecDeque::new(), seen_news: VecDeque::new(), pending: vec![], day, day_pnl: 0.0, day_start_equity: 0.0, trades_today: 0, trades_total: 0, killed: false, next_id: 1, cash_saved_ms: 0, notes: vec![], votes: BTreeMap::new(), vote_active: false, log_closed: false, closed_log: vec![], mega_earn: vec![] };
        c.load_history(now);
        c.day_start_equity = c.equity();
        c.sync_calendar_flags();
        c
    }

    fn sync_calendar_flags(&mut self) {
        let e = &self.settings.extended_hours;
        self.cal.set_extended(e.pre_on(), e.post_on());
    }

    /// Replace the market calendar (it was just read from the broker) and keep the extended hours window flags.
    pub fn set_calendar(&mut self, cal: Calendar) {
        self.cal = cal;
        self.sync_calendar_flags();
    }

    /// Lane totals from the stored trades, and the positions that were open when the app stopped.
    fn load_history(&mut self, now: i64) {
        let Some(db) = self.db.clone() else { return };
        let today_start = calendar::utc_ms_for(self.day, 0);
        db.with_conn(|c| {
            if let Ok(mut st) = c.prepare("SELECT lane, ret, pnl, exit_ms, features FROM stock_trades WHERE state='closed' ORDER BY id DESC LIMIT 3000") {
                if let Ok(rows) = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, f64>(1).unwrap_or(0.0), r.get::<_, f64>(2).unwrap_or(0.0), r.get::<_, i64>(3).unwrap_or(0), feature_num(&r.get::<_, String>(4).unwrap_or_default(), "slipRtBps")))) {
                    let mut all: Vec<_> = rows.flatten().collect();
                    all.reverse();
                    for (lane, ret, pnl, exit_ms, slip) in all {
                        let a = self.acc.entry(lane).or_default();
                        a.n += 1;
                        if pnl > 0.0 {
                            a.wins += 1;
                        }
                        a.pnl += pnl;
                        if exit_ms >= today_start {
                            a.today += pnl;
                            self.day_pnl += pnl;
                            self.trades_today += 1;
                        }
                        a.add_result(ret, slip);
                        self.trades_total += 1;
                    }
                }
            }
            if let Ok(mut st) = c.prepare("SELECT id,lane,symbol,shares,entry_ms,entry_px,stop,target,trail,time_stop_ms,swing,features FROM stock_trades WHERE state='open'") {
                if let Ok(rows) = st.query_map([], |r| {
                    let entry_px: f64 = r.get(5)?;
                    Ok(Position { id: r.get(0)?, lane: r.get(1)?, symbol: r.get(2)?, shares: r.get(3)?, entry_ms: r.get(4)?, entry_px, stop: r.get(6)?, target: r.get(7)?, trail: r.get(8)?, high_water: entry_px, time_stop_ms: r.get(9)?, swing: r.get::<_, i64>(10)? != 0, features: r.get::<_, String>(11).unwrap_or_default(), last_px: entry_px })
                }) {
                    self.positions = rows.flatten().collect();
                }
            }
            self.next_id = c.query_row("SELECT COALESCE(MAX(id),0)+1 FROM stock_trades", [], |r| r.get(0)).unwrap_or(1);
        });
        // an intraday position from an earlier day cannot be priced now: close it flat at its entry price, so no result is invented
        let stale: Vec<Position> = self.positions.iter().filter(|p| !p.swing && calendar::to_et(p.entry_ms).date != self.day).cloned().collect();
        for p in stale {
            self.positions.retain(|x| x.id != p.id);
            self.cash.credit(p.entry_px * p.shares, now, &self.cal);
            self.db_close_row(p.id, p.entry_px, now, 0.0, 0.0, 0.0, "closed while the app was off (no price, counted as flat)");
        }
        self.persist_cash(now, true);
    }

    pub fn equity(&self) -> f64 {
        self.cash.total() + self.positions.iter().map(|p| p.shares * p.last_px.max(0.0)).sum::<f64>()
    }

    pub fn open_intraday(&self) -> usize {
        self.positions.iter().filter(|p| !p.swing).count()
    }

    pub fn open_count(&self) -> usize {
        self.positions.len()
    }

    pub fn symbols(&self) -> Vec<String> {
        self.syms.keys().cloned().collect()
    }

    pub fn set_settings(&mut self, s: Settings) {
        if s.account != self.settings.account {
            self.cash.kind = s.account;
        }
        self.settings = s;
        self.sync_calendar_flags();
    }

    pub fn set_killed(&mut self, on: bool) {
        self.killed = on;
    }

    pub fn killed(&self) -> bool {
        self.killed
    }

    /// The streamed list. A symbol with an open position (or a running exit comparison) stays so it can be priced and sold, then the
    /// list fills the rest of the free slots. The result never goes over the stream cap of the free plan.
    pub fn set_universe(&mut self, list: &[String], gappers: &[String]) {
        let held: Vec<String> = {
            let mut h: Vec<String> = self.positions.iter().map(|p| p.symbol.clone()).collect();
            h.extend(self.twins.iter().map(|t| t.pos.symbol.clone()));
            h.sort();
            h.dedup();
            h
        };
        let mut keep: Vec<String> = held.into_iter().take(scanner::STREAM_CAP).collect();
        for s in list {
            if keep.len() >= scanner::STREAM_CAP {
                break;
            }
            if !keep.contains(s) {
                keep.push(s.clone());
            }
        }
        self.syms.retain(|k, _| keep.contains(k));
        for s in keep {
            self.syms.entry(s).or_default();
        }
        // twins of a symbol that no longer fits are dropped (they never held money)
        let have: HashSet<String> = self.syms.keys().cloned().collect();
        self.twins.retain(|t| have.contains(&t.pos.symbol));
        for (k, v) in self.syms.iter_mut() {
            v.gapper = gappers.contains(k);
        }
    }

    pub fn load_daily(&mut self, sym: &str, daily: Vec<Bar>) {
        let today = self.day;
        if let Some(s) = self.syms.get_mut(sym) {
            s.daily = daily.into_iter().filter(|b| calendar::to_et(b.t + 12 * 3_600_000).date < today).collect();
            let n = s.daily.len();
            if n > 260 {
                s.daily.drain(..n - 260);
            }
        }
    }

    pub fn load_profile(&mut self, sym: &str, profile: Vec<f64>) {
        if let Some(s) = self.syms.get_mut(sym) {
            s.profile = profile;
        }
    }

    fn roll_day(&mut self, now: i64) {
        let d = calendar::to_et(now).date;
        if d == self.day {
            return;
        }
        self.day = d;
        for s in self.syms.values_mut() {
            s.bars.clear();
            s.vwap = Vwap::default();
            s.cum_vol = 0.0;
            s.day_high = 0.0;
            s.pre = None;
            s.news = None;
            s.in_play = false;
            s.ext_bars.clear();
            s.ext_vwap = Vwap::default();
            s.ext_post = None;
        }
        self.mega_earn.clear();
        self.entered.clear();
        self.votes.clear();
        self.swing_checked.clear();
        for a in self.acc.values_mut() {
            a.today = 0.0;
        }
        self.day_pnl = 0.0;
        self.trades_today = 0;
        self.day_start_equity = self.equity();
    }

    // ------------------------------------------------------------------ data in

    pub fn on_quote(&mut self, sym: &str, q: Quote, now: i64) {
        self.roll_day(now);
        if let Some(s) = self.syms.get_mut(sym) {
            s.quote = Some(q);
        }
    }

    fn ingest(&mut self, sym: &str, bar: Bar) -> bool {
        let Some(open) = self.cal.open_ms(bar.t) else { return false };
        let close = self.cal.close_ms(bar.t).unwrap_or(open);
        let Some(s) = self.syms.get_mut(sym) else { return false };
        if bar.t < open {
            let (h, l) = s.pre.unwrap_or((bar.h, bar.l));
            s.pre = Some((h.max(bar.h), l.min(bar.l)));
            return false;
        }
        if bar.t >= close {
            return false;
        }
        match s.bars.back().map(|b| b.t) {
            Some(t) if bar.t < t => return false,
            Some(t) if bar.t == t => {
                *s.bars.back_mut().unwrap() = bar; // an updated bar replaces the first one
                s.vwap = Vwap::from_bars(&s.bars.iter().copied().collect::<Vec<_>>());
                s.cum_vol = s.bars.iter().map(|b| b.v).sum();
            }
            _ => {
                s.bars.push_back(bar);
                if s.bars.len() > MAX_BARS {
                    s.bars.pop_front();
                }
                s.vwap.add(&bar);
                s.cum_vol += bar.v;
            }
        }
        s.day_high = s.day_high.max(bar.h);
        true
    }

    /// Bars that already happened (start of the app in the middle of a session): kept, never traded on.
    pub fn backfill(&mut self, sym: &str, bars: &[Bar], now: i64) {
        self.roll_day(now);
        for b in bars {
            self.ingest(sym, *b);
            let bs = self.cal.session_at(b.t);
            if matches!(bs, Session::Pre | Session::After) {
                self.ingest_ext(sym, *b, bs);
            }
        }
    }

    /// Keep a bar of an extended session in its own buffer with a VWAP that starts at the session start (4:00, or the close).
    fn ingest_ext(&mut self, sym: &str, bar: Bar, bs: Session) -> bool {
        if !self.settings.extended_hours.enabled {
            return false;
        }
        let post = bs == Session::After;
        let Some(s) = self.syms.get_mut(sym) else { return false };
        if s.ext_post != Some(post) {
            s.ext_bars.clear();
            s.ext_vwap = Vwap::default();
            s.ext_post = Some(post);
        }
        match s.ext_bars.back().map(|b| b.t) {
            Some(t) if bar.t < t => return false,
            Some(t) if bar.t == t => {
                *s.ext_bars.back_mut().unwrap() = bar;
                s.ext_vwap = Vwap::from_bars(&s.ext_bars.iter().copied().collect::<Vec<_>>());
            }
            _ => {
                s.ext_bars.push_back(bar);
                if s.ext_bars.len() > MAX_BARS {
                    s.ext_bars.pop_front();
                }
                s.ext_vwap.add(&bar);
            }
        }
        true
    }

    /// A finished one minute bar. Runs every lane on it. Returns how many positions were opened.
    pub fn on_bar(&mut self, sym: &str, bar: Bar, now: i64) -> usize {
        self.roll_day(now);
        let bs = self.cal.session_at(bar.t);
        if matches!(bs, Session::Pre | Session::After) {
            self.ingest(sym, bar); // keeps the pre-market high and low
            if !self.ingest_ext(sym, bar, bs) || now - bar.t > 150_000 {
                return 0;
            }
            return self.evaluate_ext(sym, now);
        }
        if !self.ingest(sym, bar) {
            return 0;
        }
        self.recompute_in_play(now);
        // a bar that is old is history, not a signal
        if now - bar.t > 150_000 {
            return 0;
        }
        self.evaluate(sym, now)
    }

    fn recompute_in_play(&mut self, now: i64) {
        let mins = self.minutes_into_session(now);
        let rv: Vec<(String, f64)> = self.syms.iter().filter_map(|(k, s)| Some((k.clone(), Self::rvol_of(s, mins)?))).collect();
        let top = scanner::in_play(&rv, 10, self.settings.rules.min_rvol);
        let focus = self.settings.focus.clone();
        let min_etf = self.settings.params.focus_in_play_rvol;
        for (k, s) in self.syms.iter_mut() {
            s.in_play = top.contains(k);
            if focus.index_terms(k) {
                // index ETFs are always liquid: in play on a lower relative volume than the stock rule asks for
                s.in_play = rv.iter().any(|(n, r)| n == k && *r >= min_etf);
            }
        }
    }

    fn minutes_into_session(&self, now: i64) -> f64 {
        match self.cal.open_ms(now) {
            Some(o) => ((now - o) as f64 / 60_000.0).max(0.0),
            None => 0.0,
        }
    }

    fn rvol_of(s: &Sym, mins: f64) -> Option<f64> {
        let expected = expected_cum(&s.profile, mins)?;
        if expected <= 0.0 { None } else { Some(s.cum_vol / expected) }
    }

    pub fn on_news(&mut self, item: &NewsItem, scored: Scored, now: i64) {
        if self.seen_news.iter().any(|i| *i == item.id) {
            return;
        }
        self.seen_news.push_back(item.id.clone());
        if self.seen_news.len() > 600 {
            self.seen_news.pop_front();
        }
        if matches!(scored.class.as_str(), "earnings beat" | "earnings miss" | "guidance raise" | "guidance cut") {
            let ts = if item.ts > 0 { item.ts } else { now };
            for s in item.symbols.iter().filter(|s| ledger::MEGA_CAPS.contains(&s.as_str())) {
                self.mega_earn.push((s.clone(), scored.score, ts));
            }
            if self.mega_earn.len() > 50 {
                self.mega_earn.remove(0);
            }
        }
        let watched: Vec<String> = item.symbols.iter().filter(|s| self.syms.contains_key(*s)).cloned().collect();
        let ts = if item.ts > 0 { item.ts } else { now };
        for s in &watched {
            if let Some(sym) = self.syms.get_mut(s) {
                // a newer headline is never replaced by an older one
                if sym.news.as_ref().map(|(_, t)| ts >= *t).unwrap_or(true) {
                    sym.news = Some((scored.clone(), ts));
                }
                if let Some(px) = sym.quote.filter(|q| q.ok()).map(|q| q.mid()) {
                    if self.pending.len() < MAX_PENDING {
                        self.pending.push(Pending { id: item.id.clone(), sym: s.clone(), t0: now, px0: px, ret: [None; 3] });
                    }
                }
            }
        }
        let v = NewsView { id: item.id.clone(), ts, source: item.source.clone(), headline: item.headline.clone(), url: item.url.clone(), symbols: item.symbols.iter().take(6).cloned().collect(), score: scored.score, class: scored.class.clone(), flags: scored.risk_flags.clone(), ..Default::default() };
        if let Some(db) = &self.db {
            db.with_conn(|c| {
                let _ = c.execute("INSERT OR IGNORE INTO stock_news(id,ts,source,symbols,headline,url,score,class,px0) VALUES(?,?,?,?,?,?,?,?,?)", params![v.id, v.ts, v.source, v.symbols.join(","), v.headline, v.url, v.score, v.class, self.pending.iter().find(|p| p.id == v.id).map(|p| p.px0)]);
            });
        }
        self.news.push_front(v);
        self.news.truncate(MAX_NEWS);
    }

    // ------------------------------------------------------------------ snapshot and lanes

    fn build_snap(&self, sym: &str, now: i64) -> Option<Snap> {
        let s = self.syms.get(sym)?;
        let q = s.quote.filter(|q| q.ok())?;
        let bar = *s.bars.back()?;
        let prev_bar = if s.bars.len() >= 2 { s.bars[s.bars.len() - 2] } else { bar };
        let et = calendar::to_et(now);
        let open_ms = self.cal.open_ms(now)?;
        let bars: Vec<Bar> = s.bars.iter().copied().collect();
        let b5 = ind::aggregate(&bars, 5);
        let closes5: Vec<f64> = b5.iter().map(|b| b.c).collect();
        let closes1: Vec<f64> = bars.iter().map(|b| b.c).collect();
        let atr5m = if b5.len() >= 4 { ind::atr(&b5, (b5.len() - 1).min(14)) } else { None };
        let atr_daily = ind::atr(&s.daily, 14);
        let prev = s.daily.last();
        let mins = self.minutes_into_session(now);
        let gap = prev.and_then(|p| bars.first().and_then(|f| ind::gap_pct(p.c, f.o)));
        let n = bars.len();
        let ret_5m = if n >= 6 && bars[n - 6].c > 0.0 { Some((bar.c / bars[n - 6].c - 1.0) * 100.0) } else { None };
        let ten = open_ms + 29 * 60_000;
        let first_half = prev.and_then(|p| bars.iter().find(|b| b.t == ten).map(|b| (b.c / p.c - 1.0) * 100.0));
        let mut daily_closes: Vec<f64> = s.daily.iter().map(|b| b.c).collect();
        daily_closes.push(q.mid());
        let news = s.news.as_ref().map(|(sc, ts)| {
            let age = ((now - *ts) as f64 / 60_000.0).max(0.0);
            NewsInfo { score: news::effective_score(sc, age), age_min: age, risk_flag: !sc.risk_flags.is_empty() }
        });
        Some(Snap {
            symbol: sym.to_string(),
            minute: et.minute,
            price: q.ask,
            bar,
            prev_bar,
            vwap: s.vwap.value(),
            vwap_sd: s.vwap.sd(),
            ema9_5m: ind::ema_last(&closes5, 9),
            ema20_5m: ind::ema_last(&closes5, 20),
            rsi2_1m: ind::rsi(&closes1, 2),
            atr5m,
            atr_daily,
            rvol: Self::rvol_of(s, mins),
            gap_pct: gap,
            levels: ind::Levels { prev_high: prev.map(|p| p.h), prev_low: prev.map(|p| p.l), prev_close: prev.map(|p| p.c), pre_high: s.pre.map(|p| p.0), pre_low: s.pre.map(|p| p.1) },
            or5: ind::opening_range(&bars, open_ms, 5, now),
            or15: ind::opening_range(&bars, open_ms, 15, now),
            day_high_prior: if n >= 2 { Some(bars[..n - 1].iter().map(|b| b.h).fold(f64::MIN, f64::max)) } else { None },
            recent_low: Some(bars[n.saturating_sub(5)..].iter().map(|b| b.l).fold(f64::MAX, f64::min)),
            ret_5m_pct: ret_5m,
            in_play: s.in_play,
            index_terms: self.settings.focus.index_terms(sym),
            spread_bps: q.spread_bps(),
            first_half_hour_ret: first_half,
            news,
            daily_rsi2: ind::rsi(&daily_closes, 2),
            daily_sma200: ind::sma_last(&s.daily.iter().map(|b| b.c).collect::<Vec<_>>(), 200),
            daily_sma5: ind::sma_last(&daily_closes, 5),
            daily_close: q.mid(),
        })
    }

    // ------------------------------------------------------------------ extended hours

    fn build_xsnap(&self, sym: &str, now: i64, sess: Session) -> Option<XSnap> {
        let s = self.syms.get(sym)?;
        let q = s.quote.filter(|q| q.ok())?;
        let bar = *s.ext_bars.back()?;
        let post = sess == Session::After;
        if s.ext_post != Some(post) {
            return None;
        }
        let ref_close = if post { s.bars.back().map(|b| b.c).or(s.daily.last().map(|b| b.c))? } else { s.daily.last().map(|b| b.c)? };
        if ref_close <= 0.0 {
            return None;
        }
        let bars: Vec<Bar> = s.ext_bars.iter().copied().collect();
        let n = bars.len();
        let b5 = ind::aggregate(&bars, 5);
        let atr = if b5.len() >= 4 { ind::atr(&b5, (b5.len() - 1).min(14)) } else { None };
        let closes: Vec<f64> = bars.iter().map(|b| b.c).collect();
        let rvol = if n >= 15 {
            let all = bars.iter().map(|b| b.v).sum::<f64>() / n as f64;
            let recent = bars[n - 5..].iter().map(|b| b.v).sum::<f64>() / 5.0;
            if all > 0.0 { Some(recent / all) } else { None }
        } else {
            None
        };
        let fresh: Vec<&(String, f64, i64)> = self.mega_earn.iter().filter(|(_, _, t)| now - *t <= 60 * 60_000 && now >= *t).collect();
        let earn_score = fresh.iter().map(|(_, sc, _)| *sc).sum::<f64>().clamp(-6.0, 6.0);
        let earn_age_min = fresh.iter().map(|(_, _, t)| (now - *t) as f64 / 60_000.0).fold(f64::INFINITY, f64::min);
        let sma200 = ind::sma_last(&s.daily.iter().map(|b| b.c).collect::<Vec<_>>(), 200);
        Some(XSnap {
            symbol: sym.to_string(),
            post,
            minute: calendar::to_et(now).minute,
            price: q.ask,
            spread_bps: q.spread_bps(),
            bar,
            bars_n: n,
            vwap: s.ext_vwap.value(),
            vwap_sd: s.ext_vwap.sd(),
            rsi2: ind::rsi(&closes, 2),
            atr,
            ref_close,
            move_pct: Some((q.mid() / ref_close - 1.0) * 100.0),
            rvol,
            high_prior: if n >= 2 { Some(bars[..n - 1].iter().map(|b| b.h).fold(f64::MIN, f64::max)) } else { None },
            recent_low: Some(bars[n.saturating_sub(5)..].iter().map(|b| b.l).fold(f64::MAX, f64::min)),
            above_sma200: sma200.map(|m| ref_close > m),
            earn_score,
            earn_age_min: if earn_age_min.is_finite() { earn_age_min } else { f64::MAX },
            minutes_left: extended::minutes_left(&self.cal, now).unwrap_or(0),
        })
    }

    /// New entries in pre-market or after hours: focus symbols only, fresh quote, tight spread, half size, limit fills only.
    fn evaluate_ext(&mut self, sym: &str, now: i64) -> usize {
        if self.killed || self.halted() {
            return 0;
        }
        let e = self.settings.extended_hours.clone();
        let Some(sess) = extended::trading_session(&self.cal, &e, now) else { return 0 };
        let Some(left) = extended::minutes_left(&self.cal, now) else { return 0 };
        if left <= self.settings.flatten_minutes_before_close + 1 || !self.settings.focus.is_focus(sym) {
            return 0;
        }
        let Some(q) = self.syms.get(sym).and_then(|s| s.quote) else { return 0 };
        if extended::entry_block(&q, now, &e).is_some() {
            return 0;
        }
        let Some(x) = self.build_xsnap(sym, now, sess) else { return 0 };
        let tag = if x.post { "post" } else { "pre" };
        let mut opened = 0;
        for l in LANES.iter() {
            let key = (format!("{}@{tag}", l.id), sym.to_string());
            if !self.settings.lane_on(l.id) || self.entered.contains(&key) || extended::skip_reason(l.id, x.post).is_some() {
                continue;
            }
            if self.lane_open(l.id) >= self.settings.max_open_per_lane || self.positions.len() >= self.settings.max_open_total {
                continue;
            }
            if let Some(sig) = extended::evaluate(l.id, &x, &e) {
                if self.open_ext(&sig, &x, now) {
                    self.entered.insert(key);
                    opened += 1;
                }
            }
        }
        opened
    }

    fn open_ext(&mut self, sig: &Signal, x: &XSnap, now: i64) -> bool {
        let e = self.settings.extended_hours.clone();
        let Some(q) = self.syms.get(&sig.symbol).and_then(|s| s.quote) else { return false };
        if extended::entry_block(&q, now, &e).is_some() {
            return false;
        }
        self.cash.settle(now);
        let eq = self.equity();
        let mult = self.settings.focus.size_mult(&sig.symbol) * e.size_mult;
        let bp = self.cash.buying_power().min(self.symbol_room(&sig.symbol, eq));
        let want = ledger::size_shares(eq, bp, q.ask, sig.stop, self.settings.size_pct * mult, self.settings.risk_pct * mult);
        let Some(fill) = extended::ext_buy_fill(&q, want, self.settings.slip.bps_for(&sig.symbol), now, &e) else { return false };
        let Some(fill) = self.afford(fill) else { return false };
        if !self.cash.debit(fill.price * fill.shares) {
            return false;
        }
        let features = serde_json::json!({"session": if x.post { "after hours" } else { "premarket" }, "extended": true, "spreadBps": fnum(x.spread_bps), "minute": x.minute, "rvol": x.rvol.map(fnum), "movePct": x.move_pct.map(fnum), "earnScore": fnum(x.earn_score), "sizeMult": e.size_mult, "slipBps": self.settings.slip.bps_for(&sig.symbol) * e.slip_mult}).to_string();
        let mut p = Position { id: 0, lane: sig.lane.clone(), symbol: sig.symbol.clone(), shares: fill.shares, entry_ms: now, entry_px: fill.price, stop: sig.stop, target: sig.target, trail: sig.trail, high_water: fill.price, time_stop_ms: sig.time_limit_min.map(|m| now + m * 60_000), swing: false, features, last_px: q.bid };
        p.id = self.db_insert(&p, &sig.why);
        self.notes.push(format!("{} bought {} {} at {:.2} in {} ({})", sig.lane, fill.shares, sig.symbol, fill.price, extended::label(if x.post { Session::After } else { Session::Pre }).to_lowercase(), sig.why));
        self.positions.push(p);
        self.persist_cash(now, true);
        true
    }

    fn halted(&self) -> bool {
        !self.settings.paper_unlimited && self.day_start_equity > 0.0 && self.day_pnl <= -self.day_start_equity * self.settings.daily_loss_pct / 100.0
    }

    /// Dollars still free for one more position in this symbol: several lanes may hold the same symbol, but together they stay
    /// within `max_symbol_pct` of the account.
    fn symbol_room(&self, sym: &str, equity: f64) -> f64 {
        let held: f64 = self.positions.iter().filter(|p| p.symbol == sym).map(|p| p.shares * p.last_px.max(p.entry_px)).sum();
        (equity * self.settings.max_symbol_pct / 100.0 - held).max(0.0)
    }

    /// Sizing used the ask, but the fill pays slippage on top: shrink an order that the cash no longer covers.
    fn afford(&self, mut f: Fill) -> Option<Fill> {
        let bp = self.cash.buying_power();
        if f.shares * f.price > bp {
            f.shares = ledger::round_shares(bp / f.price);
        }
        if f.shares * f.price < ledger::MIN_ORDER_USD { None } else { Some(f) }
    }

    fn lane_open(&self, lane: &str) -> usize {
        self.positions.iter().filter(|p| p.lane == lane).count()
    }

    fn evaluate(&mut self, sym: &str, now: i64) -> usize {
        if self.killed || self.halted() || !self.cal.is_regular(now) {
            return 0;
        }
        let Some(mtc) = self.cal.minutes_to_close(now) else { return 0 };
        if mtc <= self.settings.flatten_minutes_before_close + 1 {
            return 0;
        }
        if !self.settings.focus.allows(sym) {
            return 0; // focus mode: only the focus symbols get new entries (anything already held is still managed)
        }
        let Some(snap) = self.build_snap(sym, now) else { return 0 };
        let mut opened = 0;
        for l in LANES.iter() {
            if !self.settings.lane_on(l.id) || self.entered.contains(&(l.id.to_string(), sym.to_string())) {
                continue;
            }
            if self.lane_open(l.id) >= self.settings.max_open_per_lane || self.positions.len() >= self.settings.max_open_total {
                continue;
            }
            if let Some(sig) = lanes::evaluate(l.id, &snap, &self.settings.params) {
                if self.open(&sig, &snap, now) {
                    opened += 1;
                }
            }
        }
        opened
    }

    fn open(&mut self, sig: &Signal, snap: &Snap, now: i64) -> bool {
        let Some(q) = self.syms.get(&sig.symbol).and_then(|s| s.quote) else { return false };
        if q.spread_bps() > self.settings.slip.max_spread_bps {
            return false;
        }
        self.cash.settle(now);
        let eq = self.equity();
        let mult = self.settings.focus.size_mult(&sig.symbol);
        let bp = self.cash.buying_power().min(self.symbol_room(&sig.symbol, eq));
        let mut want = ledger::size_shares(eq, bp, q.ask, sig.stop, self.settings.size_pct * mult, self.settings.risk_pct * mult);
        // the pattern vote: always recorded with the trade, applied only when the walk forward check passed
        let vote = self.votes.get(&sig.symbol).copied();
        // never for the swing lane: it is not replayed, so the check has nothing to say about it
        let applied = self.vote_active && !sig.swing;
        if applied {
            if let Some(v) = vote {
                // a boost may not push past the cash or the room left in this symbol
                want = ledger::round_shares((want * v.size_mult()).min(bp / q.ask));
                if want <= 0.0 {
                    return false;
                }
            }
        }
        let recent_vol = self.syms.get(&sig.symbol).and_then(|s| s.bars.back().map(|b| b.v)).unwrap_or(0.0);
        let Some(fill) = ledger::buy_fill(&q, want, self.settings.slip.bps_for(&sig.symbol), recent_vol, &self.settings.slip, now) else { return false };
        let Some(fill) = self.afford(fill) else { return false };
        if !self.cash.debit(fill.price * fill.shares) {
            return false;
        }
        let features = serde_json::json!({"rvol": snap.rvol.map(fnum), "gapPct": snap.gap_pct.map(fnum), "vwapDistPct": snap.vwap.map(|v| fnum((fill.price / v - 1.0) * 100.0)), "spreadBps": fnum(snap.spread_bps), "minute": snap.minute, "news": snap.news.map(|n| fnum(n.score)), "inPlay": snap.in_play, "vote": vote.map(|v| v.text()), "voteApplied": applied, "slipBps": self.settings.slip.bps_for(&sig.symbol)}).to_string();
        let mut p = Position { id: 0, lane: sig.lane.clone(), symbol: sig.symbol.clone(), shares: fill.shares, entry_ms: now, entry_px: fill.price, stop: sig.stop, target: sig.target, trail: sig.trail, high_water: fill.price, time_stop_ms: sig.time_limit_min.map(|m| now + m * 60_000), swing: sig.swing, features, last_px: q.bid };
        p.id = self.db_insert(&p, &sig.why);
        self.entered.insert((sig.lane.clone(), sig.symbol.clone()));
        if self.settings.twins && !sig.swing {
            self.add_twins(&p, snap.atr5m);
        }
        self.notes.push(format!("{} bought {} {} at {:.2} ({})", sig.lane, fill.shares, sig.symbol, fill.price, sig.why));
        self.positions.push(p);
        self.persist_cash(now, true);
        true
    }

    /// The same entry with other exit rules, to learn which exit suits which lane. They never touch the cash.
    fn add_twins(&mut self, p: &Position, atr5m: Option<f64>) {
        let risk = (p.entry_px - p.stop).max(p.entry_px * 0.001);
        let mut v: Vec<(&'static str, Position)> = vec![];
        let base = |t: Option<f64>, tr: Option<f64>, ts: Option<i64>| Position { target: t, trail: tr, time_stop_ms: ts, ..p.clone() };
        v.push(("stop and 2R target", base(Some(p.entry_px + 2.0 * risk), None, None)));
        v.push(("hold to the close", base(None, None, None)));
        v.push(("30 minute limit", base(None, None, Some(p.entry_ms + 30 * 60_000))));
        if let Some(a) = atr5m {
            v.push(("trail 2 ATR", base(None, Some(2.0 * a), None)));
        }
        for (name, pos) in v {
            if self.twins.len() >= MAX_TWINS {
                break;
            }
            self.twins.push(Twin { parent: p.id, exit: name, pos });
        }
    }

    // ------------------------------------------------------------------ time driven work

    fn sell_quote(&self, sym: &str, now: i64, forced: bool) -> Option<Quote> {
        let q = self.syms.get(sym)?.quote?;
        if forced && q.ok() {
            Some(Quote { ts: now, ..q }) // the session is over: close at the last known price
        } else {
            Some(q)
        }
    }

    fn after_session(&self, now: i64) -> bool {
        match self.cal.close_ms(now) {
            Some(c) => self.cal.session_at(now) != Session::Regular && now > c + 3 * 60_000,
            None => !self.cal.is_regular(now),
        }
    }

    /// Once a second: settle cash, manage exits and twins, news outcomes.
    pub fn tick(&mut self, now: i64) {
        self.roll_day(now);
        self.cash.settle(now);
        let after = self.after_session(now);
        let flatten = self.settings.flatten_minutes_before_close;
        let slip = self.settings.slip;
        let ext = self.settings.extended_hours.clone();
        let sess_now = self.cal.session_at(now);
        // positions
        let mut i = self.positions.len();
        while i > 0 {
            i -= 1;
            let sym = self.positions[i].symbol.clone();
            let swing = self.positions[i].swing;
            // intraday positions opened in extended hours (or held into after hours) follow their own deadline
            let ext_path = !swing && extended::extended_path(&self.cal, &ext, &self.positions[i]);
            let dl = if ext_path {
                let home = extended::home_of(&self.cal, self.positions[i].entry_ms);
                Some(extended::deadline(&self.cal, &ext, home, self.positions[i].entry_ms, flatten))
            } else {
                None
            };
            let forced = if swing {
                false
            } else if let Some(d) = dl {
                d.map(|(_, end)| now > end + 3 * 60_000).unwrap_or(true)
            } else {
                after
            };
            let late = dl.map(|d| d.map(|(t, _)| now >= t).unwrap_or(true));
            let Some(q) = self.sell_quote(&sym, now, forced) else { continue };
            let mut reason = if self.killed { if q.ok() && !q.stale(now, &slip) { Some(ExitReason::Kill) } else { None } } else { self.positions[i].check_exit_with(&q, now, &self.cal, flatten, &slip, late) };
            if reason.is_none() && forced && q.ok() {
                reason = Some(ExitReason::Flatten);
            }
            if reason.is_none() && swing && !self.killed {
                let et = calendar::to_et(now);
                let id = self.positions[i].id;
                if (945..=955).contains(&et.minute) && !self.swing_checked.contains(&id) && self.cal.is_regular(now) {
                    self.swing_checked.insert(id);
                    if let Some(snap) = self.build_snap(&sym, now) {
                        let held = (now - self.positions[i].entry_ms) / 86_400_000;
                        if lanes::swing_exit(&snap, held, &self.settings.params) {
                            reason = Some(ExitReason::Signal);
                        }
                    }
                }
            }
            let Some(r) = reason else { continue };
            let bps = slip.bps_for(&sym);
            // in an extended session the exit is a limit order too: it waits for a fresh, marketable quote (a forced end of session close does not)
            let as_limit = !forced && ext.allows(sess_now);
            let fill = if as_limit { extended::ext_sell_fill(&q, self.positions[i].shares, bps, now, &ext) } else { ledger::sell_fill(&q, self.positions[i].shares, bps, &slip, now) };
            let Some(fill) = fill else { continue };
            let p = self.positions.remove(i);
            self.finish(p, fill, now, r, if as_limit { bps * ext.slip_mult } else { bps });
        }
        // twins
        let mut j = self.twins.len();
        while j > 0 {
            j -= 1;
            let sym = self.twins[j].pos.symbol.clone();
            let Some(q) = self.sell_quote(&sym, now, after) else { continue };
            let mut r = self.twins[j].pos.check_exit(&q, now, &self.cal, flatten, &slip);
            if r.is_none() && after && q.ok() {
                r = Some(ExitReason::Flatten);
            }
            let Some(r) = r else { continue };
            let Some(fill) = ledger::sell_fill(&q, self.twins[j].pos.shares, slip.bps_for(&sym), &slip, now) else { continue };
            let t = self.twins.remove(j);
            let (ct, _) = close_trade(&t.pos, fill, now, r, &self.settings.fees);
            let e = self.twin_stats.entry((ct.lane.clone(), t.exit.to_string())).or_insert((0, 0.0));
            e.0 += 1;
            e.1 += ct.ret;
            if let Some(db) = &self.db {
                db.with_conn(|c| {
                    let _ = c.execute("INSERT INTO stock_twins(parent,lane,exit,symbol,ts,ret,pnl) VALUES(?,?,?,?,?,?,?)", params![t.parent, ct.lane, t.exit, ct.symbol, now, ct.ret, ct.pnl]);
                });
            }
        }
        self.news_outcomes(now);
        self.persist_cash(now, false);
    }

    fn finish(&mut self, p: Position, fill: Fill, now: i64, reason: ExitReason, exit_bps: f64) {
        let (mut ct, net) = close_trade(&p, fill, now, reason, &self.settings.fees);
        ct.slip_bps = feature_num(&p.features, "slipBps").map(|entry| entry + exit_bps);
        // keep what it cost with the trade: both slippages and the spread it was sold into
        if let (Some(db), Ok(serde_json::Value::Object(mut f))) = (&self.db, serde_json::from_str(&p.features)) {
            if let Some(rt) = ct.slip_bps {
                f.insert("slipRtBps".into(), rt.into());
            }
            if let Some(q) = self.syms.get(&p.symbol).and_then(|s| s.quote).filter(|q| q.ok()) {
                f.insert("exitSpreadBps".into(), fnum(q.spread_bps()).into());
            }
            let j = serde_json::Value::Object(f).to_string();
            db.with_conn(|c| {
                let _ = c.execute("UPDATE stock_trades SET features=? WHERE id=?", params![j, p.id]);
            });
        }
        self.cash.credit(net, now, &self.cal);
        let a = self.acc.entry(ct.lane.clone()).or_default();
        a.n += 1;
        if ct.pnl > 0.0 {
            a.wins += 1;
        }
        a.pnl += ct.pnl;
        a.today += ct.pnl;
        a.add_result(ct.ret, ct.slip_bps);
        self.day_pnl += ct.pnl;
        self.trades_today += 1;
        self.trades_total += 1;
        self.db_close_row(p.id, ct.exit_px, now, ct.fees, ct.pnl, ct.ret, &ct.reason);
        self.notes.push(format!("{} sold {} {} at {:.2}: {} ({:+.2})", ct.lane, ct.shares, ct.symbol, ct.exit_px, ct.reason, ct.pnl));
        if self.log_closed {
            let vote = serde_json::from_str::<serde_json::Value>(&p.features).ok().and_then(|v| v["vote"].as_str().map(|x| x.to_string())).unwrap_or_default();
            self.closed_log.push((ct.clone(), vote));
        }
        self.recent.push_front(ct);
        self.recent.truncate(30);
        self.persist_cash(now, true);
        if self.trades_total % REVIEW_NOTE_EVERY == 0 {
            self.write_review_note(now);
        }
    }

    /// Close everything now (kill switch or an update). Positions with no fresh quote stay and are retried each second.
    pub fn flatten(&mut self, now: i64, reason: ExitReason, swing_too: bool) -> usize {
        let slip = self.settings.slip;
        let mut n = 0;
        let mut i = self.positions.len();
        while i > 0 {
            i -= 1;
            if self.positions[i].swing && !swing_too {
                continue;
            }
            let sym = self.positions[i].symbol.clone();
            let Some(q) = self.sell_quote(&sym, now, false) else { continue };
            if let Some(fill) = ledger::sell_fill(&q, self.positions[i].shares, slip.bps_for(&sym), &slip, now) {
                let p = self.positions.remove(i);
                self.finish(p, fill, now, reason, slip.bps_for(&sym));
                n += 1;
            }
        }
        n
    }

    fn news_outcomes(&mut self, now: i64) {
        let mut done: Vec<usize> = vec![];
        for (k, p) in self.pending.iter_mut().enumerate() {
            let mid = self.syms.get(&p.sym).and_then(|s| s.quote).filter(|q| q.ok()).map(|q| q.mid());
            for i in 0..3 {
                if p.ret[i].is_none() && now >= p.t0 + OUTCOME_MINUTES[i] * 60_000 {
                    if let Some(m) = mid {
                        p.ret[i] = Some((m / p.px0 - 1.0) * 100.0);
                    }
                }
            }
            if p.ret.iter().all(|r| r.is_some()) || now > p.t0 + 75 * 60_000 {
                done.push(k);
            }
        }
        for k in done.into_iter().rev() {
            let p = self.pending.remove(k);
            if let Some(n) = self.news.iter_mut().find(|n| n.id == p.id) {
                (n.ret5, n.ret15, n.ret60) = (p.ret[0], p.ret[1], p.ret[2]);
            }
            if let Some(db) = &self.db {
                db.with_conn(|c| {
                    let _ = c.execute("UPDATE stock_news SET ret5=?, ret15=?, ret60=? WHERE id=?", params![p.ret[0], p.ret[1], p.ret[2], p.id]);
                });
            }
        }
    }

    // ------------------------------------------------------------------ storage

    fn db_insert(&mut self, p: &Position, why: &str) -> i64 {
        let id = self.next_id;
        self.next_id += 1;
        if let Some(db) = &self.db {
            db.with_conn(|c| {
                let _ = c.execute(
                    "INSERT INTO stock_trades(id,lane,symbol,shares,entry_ms,entry_px,stop,target,trail,time_stop_ms,swing,state,why,features) VALUES(?,?,?,?,?,?,?,?,?,?,?,'open',?,?)",
                    params![id, p.lane, p.symbol, p.shares, p.entry_ms, p.entry_px, p.stop, p.target, p.trail, p.time_stop_ms, p.swing as i64, why, p.features],
                );
            });
        }
        id
    }

    #[allow(clippy::too_many_arguments)]
    fn db_close_row(&self, id: i64, exit_px: f64, now: i64, fees: f64, pnl: f64, ret: f64, reason: &str) {
        if let Some(db) = &self.db {
            db.with_conn(|c| {
                let _ = c.execute("UPDATE stock_trades SET state='closed', exit_ms=?, exit_px=?, fees=?, pnl=?, ret=?, reason=? WHERE id=?", params![now, exit_px, fees, pnl, ret, reason, id]);
            });
        }
    }

    fn persist_cash(&mut self, now: i64, force: bool) {
        if !force && now - self.cash_saved_ms < 60_000 {
            return;
        }
        self.cash_saved_ms = now;
        if let (Some(db), Ok(j)) = (&self.db, serde_json::to_string(&self.cash)) {
            db.kv_set(CASH_KEY, &j);
        }
    }

    /// Start again with new pretend money: every stock trade, exit comparison and news row is deleted.
    pub fn reset(&mut self, cash: f64, now: i64) {
        self.settings.start_cash = cash;
        self.cash = Cash::new(cash, self.settings.account);
        self.positions.clear();
        self.twins.clear();
        self.twin_stats.clear();
        self.acc.clear();
        self.recent.clear();
        self.entered.clear();
        self.news.clear();
        self.pending.clear();
        self.day_pnl = 0.0;
        self.trades_today = 0;
        self.trades_total = 0;
        self.day_start_equity = cash;
        if let Some(db) = &self.db {
            db.with_conn(|c| {
                let _ = c.execute_batch("DELETE FROM stock_trades; DELETE FROM stock_twins; DELETE FROM stock_news;");
            });
            db.kv_del(settings::REVIEWED_KEY);
            self.settings.save(db);
        }
        self.persist_cash(now, true);
    }

    pub fn closed_total(&self) -> u32 {
        self.trades_total
    }

    fn write_review_note(&mut self, now: i64) {
        let text = self.review_text();
        if let Some(db) = &self.db {
            db.with_conn(|c| {
                let _ = c.execute("INSERT INTO learning_notes(ts,kind,text,source_url,mint) VALUES(?,?,?,?,?)", params![now, "stocks-review", text, "", ""]);
            });
        }
    }

    /// A plain summary of every lane, from the recorded trades. Advice only: nothing is changed by it.
    pub fn review_text(&self) -> String {
        let mut parts = vec![format!("Stock paper review after {} closed trades.", self.trades_total)];
        for l in LANES.iter() {
            let Some(a) = self.acc.get(l.id).filter(|a| a.n > 0) else { continue };
            let rets: Vec<f64> = a.returns.iter().copied().collect();
            let (_, v) = crate::stats::holdout_verdict(&rets, 20, 1000);
            parts.push(format!("{}: {} trades, {:.0}% won, net {:+.2} dollars. {}", l.name, a.n, a.wins as f64 * 100.0 / a.n as f64, a.pnl, v));
        }
        parts.join(" ")
    }

    // ------------------------------------------------------------------ view

    pub fn view(&self, now: i64, ctx: &ViewCtx) -> StocksView {
        let eq = self.equity();
        let mut lanes_v = vec![];
        for l in LANES.iter() {
            let a = self.acc.get(l.id).cloned().unwrap_or_default();
            let rets: Vec<f64> = a.returns.iter().copied().collect();
            let ci = crate::stats::bootstrap_mean_ci(&rets, 400, 7);
            let verdict = if a.n == 0 { "No trades yet.".to_string() } else { crate::stats::holdout_verdict(&rets, 20, 400).1 };
            lanes_v.push(LaneView { id: l.id.into(), name: l.name.into(), evidence: l.evidence.into(), enabled: self.settings.lane_on(l.id), swing: l.swing, trades: a.n, wins: a.wins, open: self.lane_open(l.id) as u32, pnl: a.pnl, pnl_today: a.today, avg_ret: if rets.is_empty() { None } else { Some(crate::stats::mean(&rets)) }, ci_low: ci.map(|c| c.1), ci_high: ci.map(|c| c.2), verdict, score: super::score::score(a.slips.iter().map(|x| (x.0, x.1, 1.0))), ext_note: if self.settings.extended_hours.enabled { extended::lane_note(l.id) } else { "Extended hours trading is off.".into() } });
        }
        let positions: Vec<PosView> = self.positions.iter().map(|p| PosView { id: p.id, lane: p.lane.clone(), symbol: p.symbol.clone(), shares: p.shares, entry_px: p.entry_px, last_px: p.last_px, stop: p.stop, target: p.target, pnl: p.unrealized(), entry_ms: p.entry_ms, swing: p.swing, bars: self.syms.get(&p.symbol).map(|s| { let skip = s.bars.len().saturating_sub(VIEW_BARS); s.bars.iter().skip(skip).map(|b| [b.t as f64, fnum(b.o), fnum(b.h), fnum(b.l), fnum(b.c)]).collect() }).unwrap_or_default() }).collect();
        let mut watch = vec![];
        for (k, s) in &self.syms {
            let q = s.quote.filter(|q| q.ok());
            let price = q.map(|q| q.mid()).or(s.bars.back().map(|b| b.c)).unwrap_or(0.0);
            let bars: Vec<Bar> = s.bars.iter().copied().collect();
            let b5 = ind::aggregate(&bars, 5);
            let c5: Vec<f64> = b5.iter().map(|b| b.c).collect();
            let c1: Vec<f64> = bars.iter().map(|b| b.c).collect();
            let vwap = s.vwap.value();
            let open_ms = self.cal.open_ms(now).unwrap_or(0);
            let prev = s.daily.last();
            watch.push(WatchView {
                symbol: k.clone(),
                price: fnum(price),
                spread_bps: q.map(|q| fnum(q.spread_bps())).unwrap_or(0.0),
                rvol: Self::rvol_of(s, self.minutes_into_session(now)).map(fnum),
                gap_pct: prev.and_then(|p| bars.first().and_then(|f| ind::gap_pct(p.c, f.o))).or_else(|| prev.and_then(|p| if price > 0.0 { ind::gap_pct(p.c, price) } else { None })).map(fnum),
                vwap: vwap.map(fnum),
                vwap_dist_pct: vwap.filter(|v| *v > 0.0 && price > 0.0).map(|v| fnum((price / v - 1.0) * 100.0)),
                rsi2: ind::rsi(&c1, 2).map(fnum),
                ema9: ind::ema_last(&c5, 9).map(fnum),
                ema20: ind::ema_last(&c5, 20).map(fnum),
                atr_pct: ind::atr(&s.daily, 14).filter(|_| price > 0.0).map(|a| fnum(a / price * 100.0)),
                or5_high: ind::opening_range(&bars, open_ms, 5, now).map(|r| r.0),
                or5_low: ind::opening_range(&bars, open_ms, 5, now).map(|r| r.1),
                day_high: if s.day_high > 0.0 { Some(s.day_high) } else { None },
                in_play: s.in_play,
                stale: q.map(|q| q.stale(now, &self.settings.slip)).unwrap_or(true),
                gapper: s.gapper,
            });
        }
        let mut twins: Vec<TwinView> = self.twin_stats.iter().map(|((lane, exit), (n, sum))| TwinView { lane: lane.clone(), exit: exit.clone(), trades: *n, avg_ret: sum / *n as f64 }).collect();
        twins.sort_by(|a, b| a.lane.cmp(&b.lane).then(b.avg_ret.partial_cmp(&a.avg_ret).unwrap_or(std::cmp::Ordering::Equal)));
        let session = match self.cal.session_at(now) {
            Session::Regular => "regular",
            Session::Pre => "premarket",
            Session::After => "after hours",
            Session::Closed => "closed",
        };
        let ext_active = extended::active_now(&self.cal, &self.settings.extended_hours, now);
        StocksView {
            ts: now,
            enabled: self.settings.enabled,
            crypto_enabled: ctx.crypto_enabled,
            money: "paper".into(),
            real_locked: settings::real_locked_text(ctx.reviewed),
            keys_saved: ctx.keys_saved,
            email_saved: ctx.email_saved,
            finnhub_saved: ctx.finnhub_saved,
            connected: ctx.connected,
            status: ctx.status.clone(),
            session: session.into(),
            extended_active: ext_active,
            extended_on: self.settings.extended_hours.pre_on() || self.settings.extended_hours.post_on(),
            extended_minutes_left: if ext_active { extended::minutes_left(&self.cal, now) } else { None },
            minutes_to_close: self.cal.minutes_to_close(now),
            next_open_ms: self.cal.next_open_ms(now),
            symbols: self.syms.len(),
            cap: scanner::STREAM_CAP,
            cash: self.cash.buying_power(),
            unsettled: self.cash.unsettled_total(),
            equity: eq,
            start_cash: self.settings.start_cash,
            unrealized: self.positions.iter().map(|p| p.unrealized()).sum(),
            pnl_today: self.day_pnl,
            pnl_total: eq - self.settings.start_cash,
            trades_today: self.trades_today,
            trades_total: self.trades_total,
            open_count: self.positions.len() as u32,
            paper_unlimited: self.settings.paper_unlimited,
            halted: self.halted(),
            killed: self.killed,
            reviewed: ctx.reviewed,
            review_target: REVIEW_TARGET,
            lanes: lanes_v,
            positions,
            watch,
            account: if self.cash.kind == AccountKind::Cash { "cash".into() } else { "margin".into() },
            news: self.news.iter().cloned().collect(),
            twins,
            recent: self.recent.iter().take(15).cloned().collect(),
            mem: ctx.mem.clone(),
            compare: Default::default(),
        }
    }

    // ------------------------------------------------------------------ pattern memory and time travel hooks

    pub fn set_vote(&mut self, sym: &str, v: Vote) {
        self.votes.insert(sym.to_string(), v);
    }

    pub fn set_vote_active(&mut self, on: bool) {
        self.vote_active = on;
    }

    /// Keep every closed trade (with its recorded vote) until `take_closed` is called. Off by default.
    pub fn enable_closed_log(&mut self) {
        self.log_closed = true;
    }

    pub fn take_closed(&mut self) -> Vec<(ClosedTrade, String)> {
        std::mem::take(&mut self.closed_log)
    }

    /// Today's regular session one minute bars of a symbol so far.
    pub fn day_bars(&self, sym: &str) -> Vec<Bar> {
        self.syms.get(sym).map(|s| s.bars.iter().copied().collect()).unwrap_or_default()
    }

    pub fn daily_of(&self, sym: &str) -> Vec<Bar> {
        self.syms.get(sym).map(|s| s.daily.clone()).unwrap_or_default()
    }

    pub fn rvol_now(&self, sym: &str, now: i64) -> Option<f64> {
        self.syms.get(sym).and_then(|s| Self::rvol_of(s, self.minutes_into_session(now)))
    }

    pub fn take_notes(&mut self) -> Vec<String> {
        std::mem::take(&mut self.notes)
    }

    pub fn account_kind(&self) -> AccountKind {
        self.cash.kind
    }
}

/// Usual cumulative volume `mins` minutes after the open, from the per 5 minute profile (the value at each slot's end).
pub fn expected_cum(profile: &[f64], mins: f64) -> Option<f64> {
    if profile.is_empty() || mins <= 0.0 {
        return None;
    }
    let pos = mins / 5.0;
    let i = pos.floor() as usize;
    let frac = pos - pos.floor();
    let prev = if i == 0 { 0.0 } else { profile[(i - 1).min(profile.len() - 1)] };
    let next = profile[i.min(profile.len() - 1)];
    Some(prev + (next - prev) * frac)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::FocusMode;
    use calendar::utc_ms_for;

    const DAY: Date = (2026, 12, 16);
    fn t(h: u16, m: u16) -> i64 {
        utc_ms_for(DAY, h * 60 + m)
    }
    fn daily(n: usize, close: f64) -> Vec<Bar> {
        (0..n).map(|i| Bar { t: utc_ms_for((2026, 11, 1), 12 * 60) + i as i64 * 86_400_000 - 40 * 86_400_000, o: close, h: close + 1.0, l: close - 1.0, c: close, v: 1e6 }).collect()
    }
    fn q(bid: f64, ask: f64, ts: i64) -> Quote {
        Quote { bid, ask, bid_size: 5000.0, ask_size: 5000.0, ts }
    }

    /// The older tests run in wide mode (the behavior before the SPY and QQQ focus existed).
    fn core_with(db: Option<Arc<Db>>) -> Core {
        core_for(db, &["AAPL"], FocusMode::Wide)
    }

    fn core_for(db: Option<Arc<Db>>, syms: &[&str], mode: FocusMode) -> Core {
        let mut settings = Settings { enabled: true, ..Settings::default() };
        settings.focus.mode = mode;
        let mut c = Core::new(settings, db, t(9, 0));
        c.set_universe(&syms.iter().map(|s| s.to_string()).collect::<Vec<_>>(), &[]);
        for s in syms {
            c.load_daily(s, daily(30, 100.0));
            c.load_profile(s, (1..=78).map(|i| i as f64 * 1000.0).collect());
        }
        c
    }

    /// One rising minute: price 100.2 at 9:30 up by 0.03 a minute, volume 600 (rvol about 3).
    fn feed(c: &mut Core, from: u16, to: u16) -> usize {
        feed_sym(c, "AAPL", from, to)
    }

    fn feed_sym(c: &mut Core, sym: &str, from: u16, to: u16) -> usize {
        let mut opened = 0;
        for m in from..=to {
            let mins_from_open = m - 570;
            let px = 100.0 + 0.03 * mins_from_open as f64;
            let bar = Bar { t: utc_ms_for(DAY, m), o: px - 0.01, h: px + 0.01, l: px - 0.05, c: px, v: 600.0 };
            let now = bar.t + 61_000;
            c.on_quote(sym, q(px + 0.04, px + 0.06, now), now);
            opened += c.on_bar(sym, bar, now);
            c.tick(now);
        }
        opened
    }

    #[test]
    fn expected_volume_interpolates_inside_a_slot() {
        let p = vec![1000.0, 2000.0, 3000.0];
        assert_eq!(expected_cum(&p, 5.0), Some(1000.0));
        assert_eq!(expected_cum(&p, 7.5), Some(1500.0));
        assert_eq!(expected_cum(&p, 2.5), Some(500.0));
        assert_eq!(expected_cum(&p, 0.0), None);
        assert_eq!(expected_cum(&[], 5.0), None);
    }

    #[test]
    fn one_setup_is_taken_by_several_lanes_on_the_same_symbol() {
        let mut c = core_with(None);
        let n = feed(&mut c, 570, 5 * 60 + 600 - 5 * 60 + 5); // up to 10:05
        assert!(n >= 3, "opened {n}: {:?}", c.positions.iter().map(|p| (p.lane.clone(), p.entry_px)).collect::<Vec<_>>());
        let lanes: HashSet<String> = c.positions.iter().map(|p| p.lane.clone()).collect();
        assert!(lanes.contains("orb5") && lanes.contains("orb15"), "{lanes:?}");
        assert!(c.positions.iter().all(|p| p.symbol == "AAPL"));
        let ids: HashSet<i64> = c.positions.iter().map(|p| p.id).collect();
        assert_eq!(ids.len(), c.positions.len());
        // each lane enters a symbol once a day
        let before = c.positions.len();
        feed(&mut c, 606, 610);
        assert!(c.positions.len() <= before + 1);
        // cash went down by what was paid
        assert!(c.cash.buying_power() < 10_000.0 && (c.equity() - 10_000.0).abs() < 100.0);
        // the exit comparison started: 3 or 4 twins for each entry
        assert!(c.twins.len() >= 3 * c.positions.len().min(1));
    }

    #[test]
    fn a_stop_closes_the_trade_with_fees_and_updates_cash_and_lane_totals() {
        let mut c = core_with(None);
        feed(&mut c, 570, 590);
        assert!(!c.positions.is_empty());
        let stop = c.positions.iter().map(|p| p.stop).fold(f64::MAX, f64::min);
        let before_cash = c.cash.buying_power();
        let now = t(10, 5);
        // the market falls through every stop
        let low = stop - 3.0;
        c.on_quote("AAPL", q(low, low + 0.02, now), now);
        c.tick(now);
        assert!(c.positions.is_empty(), "all stopped out");
        assert!(c.cash.buying_power() > before_cash);
        assert!(c.trades_total >= 1);
        let r = c.recent.front().unwrap();
        assert!(r.fees > 0.0 && r.pnl < 0.0 && r.reason == "stop");
        // sold at the bid minus slippage, never at the stop price
        assert!(r.exit_px < low);
        let v = c.view(now, &ViewCtx::default());
        assert!(v.lanes.iter().any(|l| l.trades > 0 && l.wins == 0));
        assert!(v.pnl_today < 0.0 && v.trades_today >= 1);
    }

    #[test]
    fn intraday_positions_are_flattened_before_the_close() {
        let mut c = core_with(None);
        feed(&mut c, 570, 590);
        assert!(c.open_intraday() > 0);
        let now = t(15, 55);
        c.on_quote("AAPL", q(100.5, 100.52, now), now);
        c.tick(now);
        assert_eq!(c.open_intraday(), 0);
        assert!(c.recent.iter().all(|r| r.reason == "flatten before close" || r.reason == "stop" || r.reason == "target" || r.reason == "trailing stop" || r.reason == "time limit"));
    }

    #[test]
    fn a_halt_leaves_positions_open_until_a_fresh_quote_then_fills_at_the_new_price() {
        let mut c = core_with(None);
        feed(&mut c, 570, 590);
        let n = c.positions.len();
        assert!(n > 0);
        // no quote for 5 minutes: nothing happens
        let later = t(10, 0) + 300_000;
        c.tick(later);
        assert_eq!(c.positions.len(), n);
        // trading resumes far below
        c.on_quote("AAPL", q(90.0, 90.05, later + 1000), later + 1000);
        c.tick(later + 1000);
        assert!(c.positions.is_empty());
        assert!(c.recent.iter().all(|r| r.exit_px < 90.0));
    }

    #[test]
    fn no_entries_when_killed_closed_or_the_quote_is_stale() {
        let mut c = core_with(None);
        c.set_killed(true);
        assert_eq!(feed(&mut c, 570, 600), 0);
        c.set_killed(false);
        // a stale quote: the bar arrives but the last quote is 40 seconds old
        let bar = Bar { t: t(9, 36), o: 100.0, h: 102.0, l: 100.0, c: 101.9, v: 5000.0 };
        c.on_quote("AAPL", q(101.8, 101.9, t(9, 36)), t(9, 36));
        let n = c.on_bar("AAPL", bar, t(9, 36) + 60_000 + 40_000);
        assert_eq!(n, 0);
        // outside the session (Saturday)
        let sat = utc_ms_for((2026, 12, 19), 10 * 60);
        let n = c.on_bar("AAPL", Bar { t: sat, ..bar }, sat + 61_000);
        assert_eq!(n, 0);
    }

    #[test]
    fn kill_flattens_everything_including_swing() {
        let mut c = core_with(None);
        feed(&mut c, 570, 590);
        let mut p = c.positions[0].clone();
        p.id = 999;
        p.swing = true;
        p.lane = "rsi2-daily".into();
        c.positions.push(p);
        c.set_killed(true);
        let now = t(10, 10);
        c.on_quote("AAPL", q(100.5, 100.52, now), now);
        c.tick(now);
        assert!(c.positions.is_empty());
        assert!(c.recent.iter().any(|r| r.reason == "kill switch"));
    }

    #[test]
    fn daily_loss_halt_only_applies_when_paper_unlimited_is_off() {
        let mut c = core_with(None);
        c.settings.paper_unlimited = false;
        c.settings.daily_loss_pct = 1.0;
        c.day_pnl = -150.0;
        assert!(c.halted());
        assert_eq!(feed(&mut c, 570, 600), 0);
        c.settings.paper_unlimited = true;
        assert!(!c.halted(), "paper take every trade mode ignores the loss stop");
    }

    #[test]
    fn focus_mode_only_opens_new_entries_on_the_focus_symbols() {
        let mut c = core_for(None, &["AAPL", "SPY", "QQQ"], FocusMode::Focus);
        assert_eq!(feed_sym(&mut c, "AAPL", 570, 600), 0, "AAPL is not a focus symbol");
        assert!(c.positions.is_empty());
        assert!(feed_sym(&mut c, "SPY", 570, 600) > 0);
        assert!(feed_sym(&mut c, "QQQ", 570, 600) > 0);
        assert!(c.positions.iter().all(|p| p.symbol == "SPY" || p.symbol == "QQQ"));
    }

    #[test]
    fn wide_mode_still_trades_every_symbol_at_full_size() {
        let mut c = core_for(None, &["AAPL", "SPY"], FocusMode::Wide);
        assert!(feed_sym(&mut c, "AAPL", 570, 600) > 0);
        let mut d = core_for(None, &["AAPL", "SPY"], FocusMode::Wide);
        assert!(feed_sym(&mut d, "SPY", 570, 600) > 0);
        let a = c.positions.iter().find(|p| p.lane == "orb5").unwrap().shares;
        let s = d.positions.iter().find(|p| p.lane == "orb5").unwrap().shares;
        assert_eq!(a, s, "wide mode sizes every name the same");
    }

    #[test]
    fn focus_plus_trades_others_at_reduced_size() {
        let mut c = core_for(None, &["AAPL", "SPY"], FocusMode::FocusPlus);
        assert!(feed_sym(&mut c, "AAPL", 570, 600) > 0);
        let mut d = core_for(None, &["AAPL", "SPY"], FocusMode::FocusPlus);
        assert!(feed_sym(&mut d, "SPY", 570, 600) > 0);
        let a = c.positions.iter().find(|p| p.lane == "orb5").unwrap().shares;
        let s = d.positions.iter().find(|p| p.lane == "orb5").unwrap().shares;
        assert!(s >= 2.0 && a < s && (a - (s * 0.5).floor()).abs() <= 1.0, "other {a} vs focus {s}");
        assert_eq!(c.settings.focus.size_mult("AAPL"), 0.5);
        assert_eq!(c.settings.focus.size_mult("SPY"), 1.0);
    }

    #[test]
    fn several_lanes_can_hold_one_symbol_within_the_symbol_cap() {
        let mut c = core_for(None, &["SPY"], FocusMode::Focus);
        c.settings.max_symbol_pct = 25.0;
        feed_sym(&mut c, "SPY", 570, 620);
        let lanes: HashSet<&str> = c.positions.iter().filter(|p| p.symbol == "SPY").map(|p| p.lane.as_str()).collect();
        assert!(lanes.len() >= 2, "{lanes:?}");
        let exposure: f64 = c.positions.iter().map(|p| p.shares * p.entry_px).sum();
        assert!(exposure <= c.equity() * 0.25 + 150.0, "exposure {exposure}");
        assert!(exposure <= c.equity());
    }

    #[test]
    fn limits_on_open_positions_per_lane_and_in_total() {
        let mut c = core_with(None);
        c.settings.max_open_total = 1;
        feed(&mut c, 570, 605);
        assert_eq!(c.positions.len(), 1);
    }

    #[test]
    fn trades_are_stored_and_a_restart_restores_cash_totals_and_swing_positions() {
        let db = Arc::new(Db::open(":memory:").unwrap());
        let mut c = core_with(Some(db.clone()));
        feed(&mut c, 570, 590);
        let now = t(10, 5);
        c.on_quote("AAPL", q(80.0, 80.02, now), now);
        c.tick(now);
        let closed = c.trades_total;
        assert!(closed > 0);
        let equity = c.equity();
        let rows: i64 = db.scalar("SELECT COUNT(*) FROM stock_trades WHERE state='closed'");
        assert_eq!(rows as u32, closed);
        // a swing position stays open across the restart; an intraday one from an earlier day is closed flat
        db.with_conn(|x| {
            x.execute("INSERT INTO stock_trades(lane,symbol,shares,entry_ms,entry_px,stop,swing,state) VALUES('rsi2-daily','SPY',5,?,500,450,1,'open')", params![now - 86_400_000]).unwrap();
            x.execute("INSERT INTO stock_trades(lane,symbol,shares,entry_ms,entry_px,stop,swing,state) VALUES('orb5','AAPL',5,?,100,99,0,'open')", params![now - 86_400_000]).unwrap();
        });
        let c2 = Core::new(Settings { enabled: true, ..Settings::default() }, Some(db.clone()), t(10, 6));
        assert_eq!(c2.trades_total, closed, "the flat close of the old intraday row is not counted as a result");
        assert_eq!(c2.positions.len(), 1);
        assert_eq!(c2.positions[0].symbol, "SPY");
        assert!((c2.cash.total() - (equity + 500.0)).abs() < 1.0, "{} vs {}", c2.cash.total(), equity);
    }

    #[test]
    fn news_is_scored_deduplicated_and_its_outcome_is_logged() {
        let db = Arc::new(Db::open(":memory:").unwrap());
        let mut c = core_with(Some(db.clone()));
        let now = t(10, 0);
        c.on_quote("AAPL", q(100.0, 100.02, now), now);
        let item = NewsItem { id: "alpaca:1".into(), source: "Benzinga via Alpaca".into(), headline: "Apple beats estimates".into(), summary: "".into(), url: "https://e.com".into(), symbols: vec!["AAPL".into(), "ZZZ".into()], ts: now };
        c.on_news(&item, news::score_text(&item.headline, ""), now);
        c.on_news(&item, news::score_text(&item.headline, ""), now);
        assert_eq!(c.news.len(), 1);
        assert_eq!(c.pending.len(), 1, "only the watched symbol is followed");
        for (mins, px) in [(5, 100.5), (15, 101.0), (60, 99.0)] {
            let at = now + mins * 60_000;
            c.on_quote("AAPL", q(px, px + 0.02, at), at);
            c.tick(at);
        }
        assert!(c.pending.is_empty());
        let n = &c.news[0];
        assert!(n.ret5.unwrap() > 0.4 && n.ret15.unwrap() > 0.9 && n.ret60.unwrap() < -0.9);
        let r60: f64 = db.with_conn(|x| x.query_row("SELECT ret60 FROM stock_news WHERE id='alpaca:1'", [], |r| r.get(0)).unwrap());
        assert!(r60 < -0.9);
        assert_eq!(n.score, 2.0);
    }

    #[test]
    fn view_shows_both_the_money_lock_and_the_watchlist() {
        let mut c = core_with(None);
        feed(&mut c, 570, 590);
        let v = c.view(t(9, 51), &ViewCtx { reviewed: 4, crypto_enabled: true, ..Default::default() });
        assert_eq!(v.money, "paper");
        assert_eq!(v.real_locked, "Locked until 100 stock paper trades are reviewed (4 so far).");
        assert_eq!(v.lanes.len(), 11);
        assert_eq!(v.watch.len(), 1);
        let w = &v.watch[0];
        assert!(w.vwap.is_some() && w.rvol.unwrap() > 1.5 && w.in_play && w.ema9.is_none() || w.ema9.is_some());
        assert_eq!(v.session, "regular");
        assert!(v.open_count > 0 && v.equity > 9_000.0);
        let json = serde_json::to_string(&v).unwrap();
        assert!(json.contains("\"moneY\"") == false && json.contains("\"realLocked\""));
    }

    #[test]
    fn reset_clears_stock_data_only() {
        let db = Arc::new(Db::open(":memory:").unwrap());
        db.kv_set("killed", "1");
        let mut c = core_with(Some(db.clone()));
        feed(&mut c, 570, 590);
        c.reset(5000.0, t(11, 0));
        assert_eq!(c.positions.len(), 0);
        assert_eq!(c.equity(), 5000.0);
        assert_eq!(db.scalar("SELECT COUNT(*) FROM stock_trades"), 0);
        assert!(db.kv_get("killed").is_some(), "crypto state is untouched");
    }

    #[test]
    fn the_universe_never_goes_over_the_stream_cap_even_with_held_positions() {
        let mut c = core_with(None);
        let list: Vec<String> = (0..30).map(|i| format!("S{i:02}")).collect();
        c.set_universe(&list, &[]);
        assert_eq!(c.symbols().len(), 30);
        // a position in a symbol that is about to leave the list
        let mut p = Position { id: 1, lane: "orb5".into(), symbol: "S29".into(), shares: 1.0, entry_ms: 0, entry_px: 10.0, stop: 9.0, target: None, trail: None, high_water: 10.0, time_stop_ms: None, swing: false, features: String::new(), last_px: 10.0 };
        c.positions.push(p.clone());
        p.id = 2;
        p.symbol = "OLD".into();
        c.syms.insert("OLD".into(), Sym::default());
        c.positions.push(p);
        // the new list is full again with different names
        let new: Vec<String> = (0..30).map(|i| format!("N{i:02}")).collect();
        c.set_universe(&new, &["N00".to_string()]);
        let have = c.symbols();
        assert!(have.len() <= scanner::STREAM_CAP, "{}", have.len());
        assert!(have.contains(&"OLD".to_string()) && have.contains(&"S29".to_string()), "held symbols stay");
        assert!(have.contains(&"N00".to_string()));
        assert!(c.syms["N00"].gapper);
    }

    #[test]
    fn an_older_headline_does_not_replace_a_newer_one() {
        let mut c = core_with(None);
        let now = t(10, 0);
        let mk = |id: &str, ts: i64| NewsItem { id: id.into(), source: "x".into(), headline: "h".into(), summary: "".into(), url: "".into(), symbols: vec!["AAPL".into()], ts };
        c.on_news(&mk("a", now), news::score_text("Apple beats estimates", ""), now);
        c.on_news(&mk("b", now - 3_600_000), news::score_text("Apple downgraded", ""), now);
        assert_eq!(c.syms["AAPL"].news.as_ref().unwrap().0.score, 2.0);
    }

    #[test]
    fn a_new_day_clears_the_session_state_but_keeps_history() {
        let mut c = core_with(None);
        feed(&mut c, 570, 590);
        assert!(!c.syms["AAPL"].bars.is_empty());
        let next = utc_ms_for((2026, 12, 17), 9 * 60);
        c.on_quote("AAPL", q(100.0, 100.02, next), next);
        assert!(c.syms["AAPL"].bars.is_empty() && c.entered.is_empty());
        assert_eq!(c.syms["AAPL"].daily.len(), 30);
    }

    // ------------------------------------------------------------------ fractional shares at real index prices

    /// SPY rising slowly near 700 dollars, from the open to `to`.
    fn feed_700(c: &mut Core, to: u16) -> usize {
        let mut opened = 0;
        for m in 570..=to {
            let px = 700.0 + 0.2 * (m - 570) as f64;
            let bar = Bar { t: utc_ms_for(DAY, m), o: px - 0.07, h: px + 0.07, l: px - 0.35, c: px, v: 600.0 };
            let now = bar.t + 61_000;
            c.on_quote("SPY", q(px + 0.28, px + 0.30, now), now);
            opened += c.on_bar("SPY", bar, now);
            c.tick(now);
        }
        opened
    }

    fn core_700() -> Core {
        let mut c = core_for(None, &["SPY"], FocusMode::Focus);
        c.load_daily("SPY", daily(30, 700.0));
        c
    }

    fn orb5_shares(c: &Core) -> Option<f64> {
        c.positions.iter().find(|p| p.lane == "orb5").map(|p| p.shares)
    }

    fn voted(expected: Option<Vote>) -> Core {
        let mut c = core_700();
        c.set_vote_active(true);
        if let Some(v) = expected {
            c.set_vote("SPY", v);
        }
        feed_700(&mut c, 600);
        c
    }

    #[test]
    fn a_700_dollar_index_is_bought_in_fractions_and_the_vote_changes_the_size() {
        let plain = orb5_shares(&voted(None)).expect("orb5 entry");
        assert!(plain > 1.0 && plain < 1.5 && plain.fract() > 0.0, "{plain}");
        let reduced = orb5_shares(&voted(Some(Vote::Reduce))).unwrap();
        let boosted = orb5_shares(&voted(Some(Vote::Boost))).unwrap();
        assert!((reduced - plain * 0.5).abs() < 0.01, "{reduced} vs {plain}");
        assert!((boosted - plain * 1.25).abs() < 0.01, "{boosted} vs {plain}");
        assert!(voted(Some(Vote::Skip)).positions.is_empty());
    }

    #[test]
    fn an_order_limited_by_cash_still_fills_after_slippage() {
        let mut c = core_700();
        c.cash = Cash::new(10_000.0, AccountKind::Margin);
        c.settings.size_pct = 100.0;
        c.settings.risk_pct = 100.0;
        c.settings.max_symbol_pct = 100.0;
        assert!(feed_700(&mut c, 600) >= 1);
        assert!(c.cash.buying_power() >= -1e-6 && c.cash.buying_power() < 50.0, "{}", c.cash.buying_power());
    }

    #[test]
    fn extended_hours_half_size_makes_a_real_position_in_a_700_dollar_index_and_closes_it() {
        let mut c = core_700();
        let mut opened = 0;
        for k in 0..30u16 {
            let (px, v) = if k < 20 { (700.0 + 0.07 * (k % 3) as f64, 100.0) } else { (700.0 + 0.7 * (k - 19) as f64, 800.0) };
            let bar = Bar { t: utc_ms_for(DAY, 16 * 60 + k), o: px - 0.07, h: px + 0.14, l: px - 0.2, c: px, v };
            let now = bar.t + 61_000;
            c.on_quote("SPY", Quote { bid: px, ask: px + 0.02, bid_size: 400.0, ask_size: 400.0, ts: now }, now);
            opened += c.on_bar("SPY", bar, now);
        }
        assert!(opened >= 1);
        let p = c.positions[0].clone();
        assert!(p.shares > 0.5 && p.shares < 1.0, "{}", p.shares);
        let at = t(19, 55);
        c.on_quote("SPY", Quote { bid: p.last_px, ask: p.last_px + 0.02, bid_size: 400.0, ask_size: 400.0, ts: at }, at);
        c.tick(at);
        assert_eq!(c.open_intraday(), 0);
    }

    // ------------------------------------------------------------------ extended hours

    /// QQQ after the close: 20 flat quiet minutes, then a burst to new highs on heavy volume. Returns how many positions opened.
    fn feed_after_hours(c: &mut Core, spread: f64, quote_age_ms: i64) -> usize {
        let mut opened = 0;
        for k in 0..30u16 {
            let m = 16 * 60 + k;
            let (px, v) = if k < 20 { (100.0 + 0.01 * (k % 3) as f64, 100.0) } else { (100.0 + 0.10 * (k - 19) as f64, 800.0) };
            let bar = Bar { t: utc_ms_for(DAY, m), o: px - 0.01, h: px + 0.02, l: px - 0.03, c: px, v };
            let now = bar.t + 61_000;
            c.on_quote("QQQ", Quote { bid: px, ask: px + spread, bid_size: 400.0, ask_size: 400.0, ts: now - quote_age_ms }, now);
            opened += c.on_bar("QQQ", bar, now);
        }
        opened
    }

    #[test]
    fn an_after_hours_entry_is_half_size_limit_filled_has_no_twins_and_flattens_at_1955() {
        let mut c = core_for(None, &["QQQ"], FocusMode::Focus);
        let n = feed_after_hours(&mut c, 0.02, 0);
        assert!(n >= 1, "opened {n}");
        // take the lane's own exits out of the way, to test the session deadline alone
        c.positions[0].time_stop_ms = None;
        c.positions[0].trail = None;
        c.positions[0].target = None;
        let p = c.positions[0].clone();
        assert_eq!(p.lane, "rvol-momentum");
        assert_eq!(c.cal.session_at(p.entry_ms), Session::After);
        assert!(c.twins.is_empty(), "no exit twins for extended entries");
        assert!(p.features.contains("after hours") && p.shares >= 1.0);
        // half size: a regular entry of this price and stop would hold more shares
        let eq = c.equity();
        let full = ledger::size_shares(eq, 10_000.0, p.entry_px, p.stop, c.settings.size_pct, c.settings.risk_pct);
        assert!(p.shares <= (full * 0.5).ceil() + 1e-9, "{} vs full {}", p.shares, full);
        // still open at 18:00 on a fresh quote that stays near the entry
        let last = p.last_px.max(p.entry_px);
        let at = |h, m| t(h, m);
        c.on_quote("QQQ", Quote { bid: last, ask: last + 0.02, bid_size: 400.0, ask_size: 400.0, ts: at(18, 0) }, at(18, 0));
        c.tick(at(18, 0));
        assert_eq!(c.open_intraday(), 1);
        // 19:55: flattened by a limit exit
        c.on_quote("QQQ", Quote { bid: last, ask: last + 0.02, bid_size: 400.0, ask_size: 400.0, ts: at(19, 55) }, at(19, 55));
        c.tick(at(19, 55));
        assert_eq!(c.open_intraday(), 0);
        assert_eq!(c.recent.front().unwrap().reason, "flatten before close");
        assert!(c.recent.front().unwrap().exit_ms == at(19, 55));
    }

    #[test]
    fn an_after_hours_exit_waits_for_a_fresh_marketable_quote_but_the_session_end_closes_it() {
        let mut c = core_for(None, &["QQQ"], FocusMode::Focus);
        feed_after_hours(&mut c, 0.02, 0);
        assert_eq!(c.open_intraday(), 1);
        c.positions[0].time_stop_ms = None;
        c.positions[0].trail = None;
        c.positions[0].target = None;
        c.positions[0].stop = 50.0;
        // 19:56 with only a 40 second old quote: the exit waits
        let late = t(19, 56);
        c.on_quote("QQQ", Quote { bid: 100.9, ask: 100.92, bid_size: 400.0, ask_size: 400.0, ts: late - 40_000 }, late);
        c.tick(late);
        assert_eq!(c.open_intraday(), 1, "no fill on a stale quote");
        // 20:04: the session is over, nothing is carried overnight
        let over = t(20, 4);
        c.tick(over);
        assert_eq!(c.open_intraday(), 0);
        assert_eq!(c.recent.front().unwrap().reason, "flatten before close");
    }

    #[test]
    fn no_extended_entry_on_a_wide_spread_a_stale_quote_or_when_it_is_switched_off() {
        let mut wide = core_for(None, &["QQQ"], FocusMode::Focus);
        assert_eq!(feed_after_hours(&mut wide, 0.10, 0), 0, "10 bps spread is past 0.05%");
        let mut stale = core_for(None, &["QQQ"], FocusMode::Focus);
        assert_eq!(feed_after_hours(&mut stale, 0.02, 45_000), 0, "a 45 second old quote is no quote");
        let mut off = core_for(None, &["QQQ"], FocusMode::Focus);
        off.set_settings(Settings { extended_hours: extended::ExtendedHours { enabled: false, ..Default::default() }, ..off.settings.clone() });
        assert_eq!(feed_after_hours(&mut off, 0.02, 0), 0);
        assert!(off.syms["QQQ"].ext_bars.is_empty(), "nothing is kept when it is off");
        let mut no_post = core_for(None, &["QQQ"], FocusMode::Focus);
        no_post.set_settings(Settings { extended_hours: extended::ExtendedHours { post: false, ..Default::default() }, ..no_post.settings.clone() });
        assert_eq!(feed_after_hours(&mut no_post, 0.02, 0), 0);
        let mut ok = core_for(None, &["QQQ"], FocusMode::Focus);
        assert!(feed_after_hours(&mut ok, 0.02, 0) >= 1);
    }

    #[test]
    fn extended_entries_are_for_the_focus_symbols_only() {
        let mut c = core_for(None, &["QQQ", "AAPL"], FocusMode::FocusPlus);
        let mut opened = 0;
        for k in 0..30u16 {
            let (px, v) = if k < 20 { (100.0 + 0.01 * (k % 3) as f64, 100.0) } else { (100.0 + 0.10 * (k - 19) as f64, 800.0) };
            let bar = Bar { t: utc_ms_for(DAY, 16 * 60 + k), o: px - 0.01, h: px + 0.02, l: px - 0.03, c: px, v };
            let now = bar.t + 61_000;
            c.on_quote("AAPL", Quote { bid: px, ask: px + 0.02, bid_size: 400.0, ask_size: 400.0, ts: now }, now);
            opened += c.on_bar("AAPL", bar, now);
        }
        assert_eq!(opened, 0, "AAPL is not a focus symbol");
    }

    #[test]
    fn regular_positions_flatten_before_the_close_unless_held_into_after_hours() {
        for hold in [false, true] {
            let mut c = core_with(None);
            let mut s = c.settings.clone();
            s.extended_hours.hold_into_after_hours = hold;
            c.set_settings(s);
            feed(&mut c, 570, 590);
            assert!(c.open_intraday() > 0);
            let quote = |c: &mut Core, now: i64| c.on_quote("AAPL", Quote { bid: 100.65, ask: 100.67, bid_size: 5000.0, ask_size: 5000.0, ts: now }, now);
            quote(&mut c, t(15, 55));
            c.tick(t(15, 55));
            if hold {
                assert!(c.open_intraday() > 0, "held into after hours");
                quote(&mut c, t(16, 10));
                c.tick(t(16, 10));
                assert!(c.open_intraday() > 0, "still held at 16:10");
                quote(&mut c, t(19, 55));
                c.tick(t(19, 55));
            }
            assert_eq!(c.open_intraday(), 0, "hold={hold}");
        }
    }

    #[test]
    fn mega_cap_earnings_headlines_feed_the_after_hours_score_and_expire() {
        let mut c = core_for(None, &["QQQ"], FocusMode::Focus);
        let now = t(16, 10);
        let item = NewsItem { id: "e1".into(), ts: now - 5 * 60_000, source: "x".into(), headline: "Apple beats estimates and raises guidance".into(), summary: String::new(), url: String::new(), symbols: vec!["AAPL".into()] };
        let sc = news::score_text(&item.headline, &item.summary);
        c.on_news(&item, sc, now);
        assert_eq!(c.mega_earn.len(), 1);
        c.on_bar("QQQ", Bar { t: utc_ms_for(DAY, 16 * 60 + 8), o: 100.0, h: 100.1, l: 99.9, c: 100.0, v: 100.0 }, now);
        c.on_quote("QQQ", q(100.0, 100.02, now), now);
        let x = c.build_xsnap("QQQ", now, Session::After).unwrap();
        assert!(x.earn_score >= 2.0 && x.earn_age_min >= 5.0 && x.earn_age_min < 6.0);
        let later = x.minute as i64;
        assert!(later > 0);
        let x2 = c.build_xsnap("QQQ", now + 2 * 3_600_000, Session::After).unwrap();
        assert_eq!(x2.earn_score, 0.0, "older than an hour");
    }
}
