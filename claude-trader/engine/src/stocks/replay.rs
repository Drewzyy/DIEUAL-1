//! Time Travel: after hours, replay past trading days minute by minute through the SAME stock lanes, paper executor, fees and fill
//! rules, with a separate ledger. A replay day runs in its own `Core` that has no database, so it cannot touch the real paper
//! balance, the top bar, the trade count or the 100 trade review. Replay trades are written only to the pattern memory file.
//! No lookahead: for day D the lanes see only bars up to the current minute, the daily history and volume profile come from days
//! before D, and the pattern vote is asked of an index that hides D and a purge gap.

use super::calendar::{self, Calendar, Date};
use super::core::Core;
use super::features::{self, DayContext};
use super::indicators::{self as ind, Bar};
use super::ledger::{ExitReason, Quote};
use super::matcher::{self, Index};
use super::settings::Settings;
use super::store::{MemStore, TradeRec};
use crate::curve::Rng;
use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

/// Stop this many minutes before the open (and keep stopped until 10 minutes after the close).
pub const STOP_BEFORE_OPEN_MIN: i64 = 30;

// ------------------------------------------------------------------ when it may run

#[derive(Debug, Clone, Copy)]
pub struct Gate {
    pub enabled: bool,
    pub stocks_on: bool,
    pub killed: bool,
    /// None when the power state is unknown (a desktop, or the probe failed): treated as plugged in.
    pub on_battery: Option<bool>,
    pub pause_on_battery: bool,
    /// Another heavy job is running (history loading, the weekly check) or a live position is open.
    pub busy: bool,
}

/// Ok(()) when a replay may run now, else the plain reason it waits.
pub fn should_run(g: &Gate, cal: &Calendar, now: i64) -> Result<(), String> {
    if !g.stocks_on {
        return Err("Stocks is off".into());
    }
    if !g.enabled {
        return Err("Time Travel is off".into());
    }
    if g.killed {
        return Err("the kill switch is on".into());
    }
    if cal.wants_connection(now) {
        return Err("the market is open or about to open".into());
    }
    if g.pause_on_battery && g.on_battery == Some(true) {
        return Err("running on battery".into());
    }
    if g.busy {
        return Err("the app is busy with something else".into());
    }
    Ok(())
}

/// Is the laptop running on battery? None when it cannot be told.
pub fn on_battery() -> Option<bool> {
    #[cfg(target_os = "linux")]
    {
        let mut any_battery = false;
        let mut mains_online = false;
        for e in std::fs::read_dir("/sys/class/power_supply").ok()?.flatten() {
            let p = e.path();
            let kind = std::fs::read_to_string(p.join("type")).unwrap_or_default();
            match kind.trim() {
                "Battery" => any_battery = true,
                "Mains" | "USB" => {
                    if std::fs::read_to_string(p.join("online")).map(|s| s.trim() == "1").unwrap_or(false) {
                        mains_online = true;
                    }
                }
                _ => {}
            }
        }
        if !any_battery { None } else { Some(!mains_online) }
    }
    #[cfg(target_os = "windows")]
    {
        #[repr(C)]
        struct Sps {
            ac: u8,
            flag: u8,
            pct: u8,
            saver: u8,
            life: u32,
            full: u32,
        }
        extern "system" {
            fn GetSystemPowerStatus(p: *mut Sps) -> i32;
        }
        let mut s = Sps { ac: 255, flag: 0, pct: 0, saver: 0, life: 0, full: 0 };
        // SAFETY: a plain out parameter of the size the system call expects.
        let ok = unsafe { GetSystemPowerStatus(&mut s) };
        if ok == 0 || s.ac == 255 || s.flag & 128 != 0 { None } else { Some(s.ac == 0) }
    }
    #[cfg(target_os = "macos")]
    {
        let out = std::process::Command::new("pmset").args(["-g", "batt"]).output().ok()?;
        let t = String::from_utf8_lossy(&out.stdout).to_string();
        if t.contains("Battery Power") { Some(true) } else if t.contains("AC Power") { Some(false) } else { None }
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
    {
        None
    }
}

/// Lower the scheduling priority of the CALLING THREAD only, so the replay never competes with the app or a game.
/// Linux: nice 15 on this thread. macOS: the background class for this thread. Windows: not done (said so in the docs).
pub fn lower_priority() {
    #[cfg(target_os = "linux")]
    // SAFETY: setpriority on the calling thread's own id; no memory effects.
    unsafe {
        let tid = libc::syscall(libc::SYS_gettid) as libc::id_t;
        libc::setpriority(libc::PRIO_PROCESS, tid, 15);
    }
    #[cfg(target_os = "macos")]
    // SAFETY: PRIO_DARWIN_THREAD with id 0 means the calling thread only; no memory effects.
    unsafe {
        libc::setpriority(libc::PRIO_DARWIN_THREAD, 0, libc::PRIO_DARWIN_BG);
    }
}

// ------------------------------------------------------------------ which day

/// A one word label for the kind of day, from the daily numbers.
pub fn regime_of(date: Date, prev_close: f64, open: f64, high: f64, low: f64, close: f64) -> &'static str {
    let (fomc, other) = super::econ::flags(date);
    if prev_close <= 0.0 {
        return "calm";
    }
    let ret = (close / prev_close - 1.0) * 100.0;
    let gap = (open / prev_close - 1.0) * 100.0;
    let range = (high - low) / prev_close * 100.0;
    if fomc {
        "fed"
    } else if ret <= -2.0 {
        "crash"
    } else if ret >= 1.5 {
        "rally"
    } else if ret <= -1.0 {
        "selloff"
    } else if gap.abs() >= 0.7 {
        "gap"
    } else if other {
        "event"
    } else if range >= 1.3 {
        "choppy"
    } else {
        "calm"
    }
}

/// (day number, regime) for every day that has stored minute bars, from the daily bars of one symbol.
pub fn candidates(daily: &[Bar], have_minutes: &HashSet<i32>) -> Vec<(i32, &'static str)> {
    let mut out = vec![];
    for i in 1..daily.len() {
        let d = features::bar_date(&daily[i]);
        let day = calendar::days_from_civil(d.0, d.1, d.2) as i32;
        if !have_minutes.contains(&day) {
            continue;
        }
        let b = &daily[i];
        out.push((day, regime_of(d, daily[i - 1].c, b.o, b.h, b.l, b.c)));
    }
    out
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct RegimeStat {
    pub days: u32,
    pub trades: u32,
    pub wins: u32,
}

pub fn regime_stats(days: &[(i32, String, u32, u32, f64)]) -> BTreeMap<String, RegimeStat> {
    let mut m: BTreeMap<String, RegimeStat> = BTreeMap::new();
    for (_, r, t, w, _) in days {
        let e = m.entry(r.clone()).or_default();
        e.days += 1;
        e.trades += t;
        e.wins += w;
    }
    m
}

/// Weight of a regime: new or rarely seen kinds of day, and kinds the lanes lose on, come up more often. Crashes and Fed days
/// always get a head start.
pub fn regime_weight(regime: &str, st: &BTreeMap<String, RegimeStat>) -> f64 {
    let s = st.get(regime).cloned().unwrap_or_default();
    let novelty = 1.0 / (1.0 + s.days as f64).sqrt();
    let weak = if s.trades >= 10 { (0.5 - s.wins as f64 / s.trades as f64).max(0.0) * 4.0 } else { 0.0 };
    let base = if regime == "crash" || regime == "fed" || regime == "selloff" { 1.0 } else { 0.4 };
    base + 2.0 * novelty + weak
}

/// Choose the next day to replay. A day already replayed counts a fifth as much.
pub fn pick_day(cands: &[(i32, &'static str)], done: &HashSet<i32>, st: &BTreeMap<String, RegimeStat>, rng: &mut Rng) -> Option<(i32, &'static str)> {
    let w: Vec<f64> = cands.iter().map(|(d, r)| regime_weight(r, st) * if done.contains(d) { 0.2 } else { 1.0 }).collect();
    let total: f64 = w.iter().sum();
    if cands.is_empty() || total <= 0.0 {
        return None;
    }
    let mut x = rng.f64() * total;
    for (i, wi) in w.iter().enumerate() {
        x -= wi;
        if x <= 0.0 {
            return Some(cands[i]);
        }
    }
    cands.last().copied()
}

// ------------------------------------------------------------------ one replay day

pub struct DayRun {
    pub date: Date,
    pub day: i32,
    pub regime: String,
    core: Core,
    bars: BTreeMap<String, Vec<Bar>>,
    /// The newest finished bar of each symbol, which the lanes get only when the next minute opens.
    held: BTreeMap<String, Bar>,
    ctx: BTreeMap<String, DayContext>,
    minutes: Vec<i64>,
    next: usize,
    open_ms: i64,
    indexes: BTreeMap<String, Arc<Index>>,
    k: usize,
    pub votes_seen: u32,
    finished: bool,
}

pub struct DayResult {
    pub trades: Vec<TradeRec>,
    pub pnl: f64,
    pub wins: u32,
}

fn synth_quote(sym: &str, price: f64, now: i64, s: &Settings) -> Quote {
    let half = s.slip.bps_for(sym).max(1.0) / 2e4;
    Quote { bid: price * (1.0 - half), ask: price * (1.0 + half), bid_size: 100_000.0, ask_size: 100_000.0, ts: now }
}

impl DayRun {
    /// Prepare day `date` for the focus symbols. Everything the lanes may read before the open comes from days before `date`.
    pub fn new(store: &MemStore, settings: &Settings, date: Date, regime: &str, indexes: BTreeMap<String, Arc<Index>>) -> Option<DayRun> {
        let day = calendar::days_from_civil(date.0, date.1, date.2) as i32;
        let open_ms = calendar::utc_ms_for(date, calendar::OPEN_MIN);
        let mut s = settings.clone();
        s.enabled = true;
        s.twins = false;
        // every lane trades as if it were alone: a very large pretend account with the same dollar size per trade, and no limit
        // that one lane's positions could use up for another
        const BIG: f64 = 1e9;
        s.size_pct = s.size_pct * s.start_cash / BIG;
        s.start_cash = BIG;
        s.account = super::ledger::AccountKind::Margin;
        s.risk_pct = 100.0;
        s.max_symbol_pct = 100.0;
        s.max_open_per_lane = usize::MAX;
        s.max_open_total = usize::MAX;
        s.paper_unlimited = true;
        // the daily swing lane holds positions for days, which one replayed day cannot show: it is not replayed
        s.lanes.insert("rsi2-daily".into(), false);
        let syms: Vec<String> = s.focus.symbols.iter().map(|x| x.to_ascii_uppercase()).collect();
        let mut core = Core::new(s.clone(), None, open_ms - 60_000);
        core.enable_closed_log();
        core.set_universe(&syms, &[]);
        let mut bars = BTreeMap::new();
        let mut ctx = BTreeMap::new();
        let sectors: Vec<Vec<Bar>> = SECTORS.iter().map(|x| store.get_daily(x)).collect();
        let sec_refs: Vec<&[Bar]> = sectors.iter().map(|v| v.as_slice()).collect();
        let vix = store.get_daily(VIX_PROXY);
        for sym in &syms {
            let b = store.get_bars(sym, day)?;
            if b.len() < 200 {
                return None;
            }
            let daily = store.get_daily(sym);
            // volume profile from the 10 stored days before this one (same data feed as the day itself)
            let prior_days: Vec<i32> = store.bar_days(sym).into_iter().filter(|d| *d < day).rev().take(10).collect();
            let prior: Vec<Vec<Bar>> = prior_days.iter().filter_map(|d| store.get_bars(sym, *d)).collect();
            let prior_refs: Vec<&[Bar]> = prior.iter().map(|v| v.as_slice()).collect();
            let profile = features::profile_from_days(&prior_refs);
            core.load_daily(sym, daily.clone());
            core.load_profile(sym, ind::cumulative_profile(&prior.iter().map(|d| slot_volumes(d)).collect::<Vec<_>>(), features::SLOTS));
            ctx.insert(sym.clone(), features::context_for(date, &daily, &sec_refs, if vix.is_empty() { None } else { Some(&vix) }, profile));
            bars.insert(sym.clone(), b);
        }
        let mut minutes: Vec<i64> = bars.values().flat_map(|v| v.iter().map(|b| b.t)).filter(|t| *t >= open_ms && *t < open_ms + 390 * 60_000).collect();
        minutes.sort_unstable();
        minutes.dedup();
        Some(DayRun { date, day, regime: regime.to_string(), core, bars, held: BTreeMap::new(), ctx, minutes, next: 0, open_ms, indexes, k: s.memory.k, votes_seen: 0, finished: false })
    }

    pub fn total_minutes(&self) -> usize {
        self.minutes.len()
    }
    pub fn position(&self) -> usize {
        self.next
    }
    pub fn done(&self) -> bool {
        self.finished
    }
    /// Replay clock of the minute that comes next, New York minutes after midnight.
    pub fn clock_minute(&self) -> u16 {
        self.minutes.get(self.next).map(|t| calendar::to_et(*t).minute).unwrap_or(0)
    }
    pub fn trades_so_far(&self) -> usize {
        self.core.closed_total() as usize
    }

    /// Replay one minute. Returns false when the day is over.
    pub fn step(&mut self) -> bool {
        if self.finished {
            return false;
        }
        let Some(&t) = self.minutes.get(self.next) else {
            self.finish_day();
            return false;
        };
        self.next += 1;
        let settings = self.core.settings.clone();
        let syms: Vec<String> = self.bars.keys().cloned().collect();
        for sym in &syms {
            let Some(bar) = self.bars[sym].iter().find(|b| b.t == t).copied() else { continue };
            // four prices inside the minute so stops and targets see the high and the low: open, then the nearer extreme first
            let pts = if bar.c >= bar.o { [bar.o, bar.l, bar.h, bar.c] } else { [bar.o, bar.h, bar.l, bar.c] };
            for (i, p) in pts.iter().enumerate() {
                let now = t + i as i64 * 15_000;
                self.core.on_quote(sym, synth_quote(sym, *p, now, &settings), now);
                self.core.tick(now);
                // the lanes act on the bar before this one once this one has opened, so an entry pays this open. The last bar
                // of the day has no next one and can start no trade.
                if i == 0 {
                    if let Some(prev) = self.held.insert(sym.clone(), bar) {
                        self.vote_for(sym, prev.t);
                        self.core.on_bar(sym, prev, now);
                    }
                }
            }
        }
        self.core.tick(t + 59_000);
        self.core.take_notes();
        if self.next >= self.minutes.len() {
            self.finish_day();
            return false;
        }
        true
    }

    /// At the end of each 5 minute slot ask the memory (as of this day) and give the lanes the answer.
    fn vote_for(&mut self, sym: &str, t: i64) {
        // minute t is finished: the vote uses it and nothing after it
        if (t - self.open_ms) / 60_000 % 5 != 4 {
            return;
        }
        let Some(idx) = self.indexes.get(sym).cloned() else { return };
        let (Some(bars), Some(ctx)) = (self.bars.get(sym), self.ctx.get(sym)) else { return };
        let n = bars.partition_point(|b| b.t <= t);
        let Some(f) = features::slot_features(&bars[..n], self.open_ms, ctx, None) else { return };
        let slot = ((t - self.open_ms) / 300_000) as u8;
        if let Some(m) = idx.query(&f, slot, self.day, matcher::PURGE_DAYS, self.k) {
            self.core.set_vote(sym, matcher::vote_of(&m));
            self.votes_seen += 1;
        }
    }

    fn finish_day(&mut self) {
        if self.finished {
            return;
        }
        self.finished = true;
        let close = self.open_ms + 390 * 60_000;
        self.core.tick(close + 4 * 60_000);
        self.core.flatten(close + 4 * 60_000, ExitReason::Flatten, true);
    }

    /// Collect the day's trades. Call after `done()`.
    pub fn result(&mut self) -> DayResult {
        let closed = self.core.take_closed();
        let mut pnl = 0.0;
        let mut wins = 0;
        let trades: Vec<TradeRec> = closed
            .into_iter()
            .map(|(c, vote)| {
                pnl += c.pnl;
                if c.pnl > 0.0 {
                    wins += 1;
                }
                TradeRec { src: "replay".into(), day: self.day, lane: c.lane, symbol: c.symbol, entry_ms: c.entry_ms, exit_ms: c.exit_ms, entry_px: c.entry_px, exit_px: c.exit_px, shares: c.shares, fees: c.fees, pnl: c.pnl, ret: c.ret, reason: c.reason, vote, regime: self.regime.clone(), slip_bps: c.slip_bps }
            })
            .collect();
        DayResult { trades, pnl, wins }
    }
}

fn slot_volumes(day: &[Bar]) -> Vec<f64> {
    let Some(first) = day.first() else { return vec![] };
    let open = first.t - first.t.rem_euclid(300_000);
    let mut v = vec![0.0; features::SLOTS];
    for b in day {
        let s = ((b.t - open) / 300_000) as usize;
        if s < features::SLOTS {
            v[s] += b.v;
        }
    }
    v
}

/// Sector funds and the fear gauge proxy used as context everywhere (history loader, replay, live).
pub const SECTORS: [&str; 11] = ["XLK", "XLF", "XLE", "XLV", "XLY", "XLP", "XLI", "XLU", "XLB", "XLRE", "XLC"];
pub const VIX_PROXY: &str = "VIXY";

/// Store a finished day: the trades go to the replay ledger (never to the real one) and the day's summary row is written.
pub fn record(store: &MemStore, run: &mut DayRun, ts: i64, speed: f64) -> DayResult {
    let r = run.result();
    store.drop_replay_day(run.day); // a day replayed again counts once
    for t in &r.trades {
        store.add_trade(t);
    }
    store.add_replay_day(run.day, ts, &run.regime, r.trades.len() as u32, r.wins, r.pnl, speed);
    r
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stocks::calendar::utc_ms_for;
    use crate::stocks::db_free::fake_session;

    const D: Date = (2026, 12, 16);
    const DAY: i32 = 20_803;

    fn settings() -> Settings {
        let mut s = Settings::default();
        s.focus.symbols = vec!["SPY".into()];
        s
    }

    /// Three quiet earlier days, then a day that breaks out of its first 5 minute range on heavy volume.
    fn seeded_store() -> MemStore {
        let st = MemStore::open(":memory:").unwrap();
        let mut daily = vec![];
        for i in 0..30 {
            let d = calendar::civil_from_days(DAY as i64 - 30 + i);
            let o = utc_ms_for(d, 0);
            daily.push(Bar { t: o, o: 500.0, h: 502.0, l: 498.0, c: 500.0, v: 1e6 });
        }
        daily.push(Bar { t: utc_ms_for(D, 0), o: 500.0, h: 506.0, l: 499.0, c: 505.0, v: 2e6 });
        st.put_daily("SPY", &daily);
        for k in 1..=3 {
            let d = calendar::civil_from_days(DAY as i64 - k);
            st.put_bars("SPY", DAY - k as i32, "iex", &fake_session(d, 500.0, 0.0, 500.0));
        }
        st.put_bars("SPY", DAY, "iex", &fake_session(D, 500.0, 1.2, 5000.0));
        st
    }

    #[test]
    fn a_breakout_day_trades_and_the_trades_are_tagged_replay() {
        let st = seeded_store();
        let mut run = DayRun::new(&st, &settings(), D, "rally", BTreeMap::new()).expect("day");
        while run.step() {}
        assert!(run.done());
        let r = record(&st, &mut run, 1, 60.0);
        assert!(!r.trades.is_empty(), "the lanes should trade a clean opening range breakout");
        assert!(r.trades.iter().all(|t| t.src == "replay" && t.regime == "rally" && t.day == DAY));
        assert_eq!(st.trade_count("replay") as usize, r.trades.len());
        assert_eq!(st.trade_count("live"), 0);
        assert_eq!(st.replay_days().len(), 1);
        // every position was closed at the end of the day
        assert!(r.trades.iter().all(|t| t.exit_ms >= t.entry_ms));
    }

    #[test]
    fn lanes_do_not_compete_in_replay_and_a_repeated_day_counts_once() {
        let st = seeded_store();
        let lanes_with = |s: &Settings| {
            let mut run = DayRun::new(&st, s, D, "rally", BTreeMap::new()).unwrap();
            while run.step() {}
            let r = record(&st, &mut run, 1, 60.0);
            r.trades.iter().map(|t| (t.lane.clone(), t.entry_ms)).collect::<std::collections::BTreeSet<_>>()
        };
        let roomy = lanes_with(&settings());
        let n = st.trade_count("replay");
        let mut tight = settings();
        tight.max_symbol_pct = 1.0;
        tight.max_open_total = 1;
        assert_eq!(lanes_with(&tight), roomy, "live account limits do not reach the replay");
        assert_eq!(st.trade_count("replay"), n, "the same day again replaces its rows");
    }

    #[test]
    fn the_real_paper_ledger_is_not_touched_by_a_replay() {
        let db = Arc::new(crate::db::Db::open(":memory:").unwrap());
        let live = Core::new(Settings::default(), Some(db.clone()), utc_ms_for(D, 600));
        let (eq, total) = (live.equity(), live.closed_total());
        let cash_before = db.kv_get("stocks.cash");
        let st = seeded_store();
        let mut run = DayRun::new(&st, &settings(), D, "rally", BTreeMap::new()).unwrap();
        while run.step() {}
        let _ = record(&st, &mut run, 1, 60.0);
        let rows: i64 = db.with_conn(|c| c.query_row("SELECT COUNT(*) FROM stock_trades", [], |r| r.get(0)).unwrap());
        assert_eq!(rows, 0);
        assert_eq!((live.equity(), live.closed_total()), (eq, total));
        assert_eq!(db.kv_get("stocks.cash"), cash_before, "the replay saved no cash either");
        assert_eq!(db.with_conn(|c| c.query_row::<i64, _, _>("SELECT COUNT(*) FROM learning_notes", [], |r| r.get(0)).unwrap()), 0);
    }

    #[test]
    fn an_entry_fills_at_the_next_open_and_the_last_bar_fills_nothing() {
        let st = seeded_store();
        // every minute opens half a dollar above the minute before it closed
        let mut bars = st.get_bars("SPY", DAY).unwrap();
        for i in 1..bars.len() {
            bars[i].o = bars[i - 1].c + 0.5;
            bars[i].h = bars[i].h.max(bars[i].o);
        }
        st.put_bars("SPY", DAY, "iex", &bars);
        let mut run = DayRun::new(&st, &settings(), D, "rally", BTreeMap::new()).unwrap();
        while run.step() {}
        let trades = run.result().trades;
        assert!(!trades.is_empty());
        let stored = st.get_bars("SPY", DAY).unwrap();
        for t in &trades {
            let bar = stored.iter().find(|b| b.t == t.entry_ms).expect("entries are at the open of a minute");
            assert!((t.entry_px - bar.o * 1.0003).abs() < 0.03, "{} vs open {}", t.entry_px, bar.o);
            assert_eq!(t.slip_bps, Some(4.0));
        }
        // end the day on the bar that made the first signal
        let first = trades.iter().map(|t| t.entry_ms).min().unwrap();
        let mut cut = DayRun::new(&st, &settings(), D, "rally", BTreeMap::new()).unwrap();
        cut.minutes.retain(|m| *m < first);
        while cut.step() {}
        assert!(cut.result().trades.is_empty());
    }

    #[test]
    fn replay_never_reads_bars_after_the_minute_it_is_on() {
        // changing the bars after minute 120 must not change anything that happened before it
        let st = seeded_store();
        let mut a = DayRun::new(&st, &settings(), D, "rally", BTreeMap::new()).unwrap();
        for _ in 0..120 {
            a.step();
        }
        let early_a = a.core.take_closed().len() + a.trades_so_far();
        let mut bars = st.get_bars("SPY", DAY).unwrap();
        for b in bars.iter_mut().skip(120) {
            b.c *= 0.9;
            b.o *= 0.9;
            b.h *= 0.9;
            b.l *= 0.9;
        }
        st.put_bars("SPY", DAY, "iex", &bars);
        let mut b = DayRun::new(&st, &settings(), D, "rally", BTreeMap::new()).unwrap();
        for _ in 0..120 {
            b.step();
        }
        let early_b = b.core.take_closed().len() + b.trades_so_far();
        assert_eq!(early_a, early_b);
    }

    #[test]
    fn the_pattern_index_wiring_cannot_see_the_day_or_the_purge_gap() {
        use crate::stocks::matcher::tests::fake_rows;
        use crate::stocks::matcher::{Index, MAX_ROWS, PURGE_DAYS};
        let st = seeded_store();
        let clean_rows = fake_rows(400, true, 5);
        let run_with = |rows: Vec<crate::stocks::features::Row>| {
            let mut m = BTreeMap::new();
            m.insert("SPY".to_string(), Arc::new(Index::build(rows, MAX_ROWS)));
            let mut run = DayRun::new(&st, &settings(), D, "rally", m).unwrap();
            while run.step() {}
            let votes = run.votes_seen;
            (run.result().trades.iter().map(|t| (t.lane.clone(), t.entry_ms, t.exit_ms, t.vote.clone())).collect::<Vec<_>>(), votes)
        };
        let (base, votes) = run_with(clean_rows.clone());
        assert!(votes > 0, "the vote must actually have been asked");
        // copies of every scenario with extreme outcomes, placed ON the day, inside the purge gap and after it: nothing may change
        let mut poisoned = clean_rows.clone();
        for r in clean_rows.iter() {
            for off in [0, -(PURGE_DAYS - 1), 1, 5] {
                poisoned.push(crate::stocks::features::Row { day: DAY + off, f: [30_000; 6], ..*r });
            }
        }
        assert_eq!(run_with(poisoned).0, base);
    }

    #[test]
    fn battery_market_open_and_other_pauses() {
        let cal = Calendar::default();
        let g = Gate { enabled: true, stocks_on: true, killed: false, on_battery: Some(false), pause_on_battery: true, busy: false };
        let night = utc_ms_for(D, 20 * 60 + 30);
        assert!(should_run(&g, &cal, night).is_ok());
        assert!(should_run(&Gate { on_battery: Some(true), ..g }, &cal, night).unwrap_err().contains("battery"));
        assert!(should_run(&Gate { on_battery: Some(true), pause_on_battery: false, ..g }, &cal, night).is_ok());
        assert!(should_run(&Gate { on_battery: None, ..g }, &cal, night).is_ok(), "unknown power counts as plugged in");
        assert!(should_run(&Gate { enabled: false, ..g }, &cal, night).is_err());
        assert!(should_run(&Gate { stocks_on: false, ..g }, &cal, night).is_err());
        assert!(should_run(&Gate { killed: true, ..g }, &cal, night).is_err());
        assert!(should_run(&Gate { busy: true, ..g }, &cal, night).is_err());
        // 31 minutes before the open it may run, 29 minutes before it must not, and not during the session either
        assert!(should_run(&g, &cal, utc_ms_for(D, 570 - 31)).is_ok());
        assert!(should_run(&g, &cal, utc_ms_for(D, 570 - 29)).unwrap_err().contains("open"));
        assert!(should_run(&g, &cal, utc_ms_for(D, 600)).is_err());
        assert!(should_run(&g, &cal, utc_ms_for(D, 16 * 60 + 5)).is_err(), "still inside the 10 minutes after the close");
        assert!(should_run(&g, &cal, utc_ms_for(D, 16 * 60 + 11)).is_ok());
        // a weekend is closed all day
        assert!(should_run(&g, &cal, utc_ms_for((2026, 12, 19), 11 * 60)).is_ok());
    }

    #[test]
    fn day_choice_favours_the_weak_and_the_unseen_and_includes_crashes() {
        let cands: Vec<(i32, &'static str)> = (0..300).map(|i| (i, ["calm", "calm", "calm", "crash", "fed", "rally"][i as usize % 6])).collect();
        let mut st = BTreeMap::new();
        st.insert("calm".to_string(), RegimeStat { days: 200, trades: 400, wins: 220 });
        st.insert("rally".to_string(), RegimeStat { days: 30, trades: 100, wins: 20 });
        let mut rng = Rng::new(42);
        let mut counts: BTreeMap<&str, u32> = BTreeMap::new();
        for _ in 0..3000 {
            let (_, r) = pick_day(&cands, &HashSet::new(), &st, &mut rng).unwrap();
            *counts.entry(r).or_default() += 1;
        }
        assert!(counts["crash"] > 0 && counts["fed"] > 0, "{counts:?}");
        // per day, a crash day (never replayed, always favoured) comes up far more often than a plain calm day
        assert!(counts["crash"] as f64 / 50.0 > 3.0 * counts["calm"] as f64 / 150.0, "{counts:?}");
        assert!(counts["rally"] as f64 / 50.0 > counts["calm"] as f64 / 150.0, "weak regime comes up more: {counts:?}");
        assert!(pick_day(&[], &HashSet::new(), &st, &mut rng).is_none());
        // a day already replayed counts less
        let done: HashSet<i32> = (0..300).filter(|d| d % 6 == 3).collect();
        let (mut crash_done, mut other) = (0, 0);
        for _ in 0..2000 {
            let (_, r) = pick_day(&cands, &done, &st, &mut rng).unwrap();
            if r == "crash" { crash_done += 1 } else { other += 1 }
        }
        assert!(crash_done < other);
    }

    #[test]
    fn regimes_are_labelled_from_the_daily_numbers() {
        assert_eq!(regime_of((2022, 9, 21), 100.0, 100.0, 101.0, 99.0, 100.0), "fed");
        assert_eq!(regime_of((2022, 9, 22), 100.0, 99.0, 99.5, 96.0, 97.0), "crash");
        assert_eq!(regime_of((2022, 9, 22), 100.0, 100.0, 102.5, 100.0, 102.0), "rally");
        assert_eq!(regime_of((2022, 9, 22), 100.0, 100.1, 100.5, 99.8, 100.2), "calm");
        assert_eq!(regime_of((2022, 9, 22), 100.0, 101.0, 101.2, 100.8, 101.0), "gap");
    }
}
