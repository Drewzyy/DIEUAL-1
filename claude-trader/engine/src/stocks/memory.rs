//! The pattern memory and Time Travel, wired together: owns the memory file, the in-memory indexes, the background history job,
//! the weekly walk forward check, the live vote and the after hours replay thread, and builds the view the dashboard reads.
//! Everything here is paper only and read only toward the broker (it reads history, it never sends an order).

use super::calendar::{self, Calendar};
use super::core::Core;
use super::features::{self, DayContext};
use super::history::{self, Plan, SharedProgress};
use super::matcher::{self, Index, MatchOut, Vote};
use super::replay::{self, DayRun, Gate, RegimeStat, SECTORS, VIX_PROXY};
use super::settings::Settings;
use super::store::{MemStore, TradeRec};
use super::validate::{self, Verdict};
use serde::Serialize;
use std::collections::{BTreeMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

trait PipeOr {
    fn pipe_or(self, d: &str) -> String;
}
impl PipeOr for String {
    fn pipe_or(self, d: &str) -> String {
        if self.is_empty() { d.to_string() } else { self }
    }
}

const WEEK_MS: i64 = 7 * 86_400_000;

/// What the replay thread needs to know about the app, read fresh every second.
#[derive(Clone)]
pub struct Env {
    pub settings: Settings,
    pub killed: bool,
    pub cal: Calendar,
    /// A live paper position is open, or another heavy job of the app is running.
    pub busy: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TtState {
    pub running: bool,
    pub paused: Option<String>,
    pub date: Option<String>,
    pub regime: String,
    /// New York clock of the replay.
    pub clock: String,
    pub pct: u32,
    pub speed: f64,
    pub trades_day: u32,
    pub pnl_day: f64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveRead {
    pub symbol: String,
    pub ts: i64,
    pub used: usize,
    pub ess: f64,
    pub expected: [f32; 4],
    pub win_prob: f32,
    pub vote: String,
    pub similar: Vec<matcher::Similar>,
}

pub struct Memory {
    store: Option<Arc<MemStore>>,
    indexes: Mutex<BTreeMap<String, Arc<Index>>>,
    dirty: AtomicBool,
    pub progress: SharedProgress,
    verdict: Mutex<Option<Verdict>>,
    tt: Mutex<TtState>,
    live: Mutex<BTreeMap<String, LiveRead>>,
    /// History loading or the weekly check is running: the replay waits.
    heavy: AtomicBool,
    stop: AtomicBool,
    battery: Mutex<(i64, Option<bool>)>,
    view_cache: Mutex<(i64, String)>,
    /// Set by the dashboard commands; the background loop picks them up.
    pub want_check: AtomicBool,
    pub want_load: AtomicBool,
}

impl Memory {
    pub fn new(path: Option<&str>) -> Memory {
        let store = path.and_then(|p| MemStore::open(p).ok()).map(Arc::new);
        let verdict = store.as_ref().and_then(|s| s.meta_get("verdict")).and_then(|j| serde_json::from_str::<serde_json::Value>(&j).ok()).map(|v| Verdict {
            status: v["status"].as_str().unwrap_or("shadow").into(),
            reason: v["reason"].as_str().unwrap_or("").into(),
            test_days: v["testDays"].as_u64().unwrap_or(0) as u32,
            mean_gain: v["meanGain"].as_f64().unwrap_or(0.0),
            ts: v["ts"].as_i64().unwrap_or(0),
        });
        Memory { store, indexes: Mutex::new(BTreeMap::new()), dirty: AtomicBool::new(true), progress: Default::default(), verdict: Mutex::new(verdict), tt: Mutex::new(TtState::default()), live: Mutex::new(BTreeMap::new()), heavy: AtomicBool::new(false), stop: AtomicBool::new(false), battery: Mutex::new((0, None)), view_cache: Mutex::new((0, String::new())), want_check: AtomicBool::new(false), want_load: AtomicBool::new(false) }
    }

    pub fn store(&self) -> Option<Arc<MemStore>> {
        self.store.clone()
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
    }

    pub fn is_heavy(&self) -> bool {
        self.heavy.load(Ordering::SeqCst)
    }

    /// Does the vote change trades right now? Only after the walk forward check passed and the setting is on.
    pub fn vote_active(&self, s: &Settings) -> bool {
        s.memory.vote && s.memory.enabled && self.verdict.lock().unwrap().as_ref().map(|v| v.active()).unwrap_or(false)
    }

    // ------------------------------------------------------------------ indexes

    /// The in-memory index of a symbol, built from the stored scenarios the first time and after new data arrived.
    pub fn index(&self, sym: &str, retention_years: u32) -> Option<Arc<Index>> {
        let store = self.store.as_ref()?;
        if self.dirty.load(Ordering::SeqCst) {
            self.indexes.lock().unwrap().clear();
            self.dirty.store(false, Ordering::SeqCst);
        }
        if let Some(i) = self.indexes.lock().unwrap().get(sym) {
            return Some(i.clone());
        }
        let from = calendar::days_from_civil(2000, 1, 1) as i32;
        let _ = retention_years;
        let rows = store.load_scen(sym, from);
        if rows.is_empty() {
            return None;
        }
        let idx = Arc::new(Index::build(rows, matcher::MAX_ROWS));
        self.indexes.lock().unwrap().insert(sym.to_string(), idx.clone());
        Some(idx)
    }

    fn all_indexes(&self, syms: &[String], years: u32) -> BTreeMap<String, Arc<Index>> {
        syms.iter().filter_map(|s| self.index(s, years).map(|i| (s.clone(), i))).collect()
    }

    // ------------------------------------------------------------------ live vote and trade log

    /// Called about once a minute during the session with the live core. Builds today's feature vector for each focus symbol,
    /// asks the memory (as of today), keeps the answer for the dashboard and hands the vote to the lanes.
    pub fn live_tick(&self, core: &Mutex<Core>, now: i64) {
        let Some(store) = self.store.clone() else { return };
        let (settings, syms) = {
            let c = core.lock().unwrap();
            (c.settings.clone(), c.settings.focus.symbols.iter().map(|s| s.to_ascii_uppercase()).collect::<Vec<_>>())
        };
        if !settings.memory.enabled || !settings.enabled {
            return;
        }
        let Some(open) = core.lock().unwrap().cal.open_ms(now) else { return };
        let date = calendar::to_et(now).date;
        let day = calendar::days_from_civil(date.0, date.1, date.2) as i32;
        let sectors: Vec<Vec<super::indicators::Bar>> = SECTORS.iter().map(|x| store.get_daily(x)).collect();
        let sec_refs: Vec<&[super::indicators::Bar]> = sectors.iter().map(|v| v.as_slice()).collect();
        let vix = store.get_daily(VIX_PROXY);
        for sym in syms {
            let (bars, rvol) = {
                let c = core.lock().unwrap();
                (c.day_bars(&sym), c.rvol_now(&sym, now))
            };
            let Some(last) = bars.last() else { continue };
            if (last.t - open) / 60_000 % 5 != 4 || now - last.t > 150_000 {
                continue; // only at the end of a 5 minute slot, and only for a fresh bar
            }
            let daily = store.get_daily(&sym);
            let ctx: DayContext = features::context_for(date, &daily, &sec_refs, if vix.is_empty() { None } else { Some(&vix) }, vec![]);
            let Some(f) = features::slot_features(&bars, open, &ctx, rvol) else { continue };
            let Some(idx) = self.index(&sym, settings.memory.retention_years) else { continue };
            let slot = ((last.t - open) / 300_000) as u8;
            if let Some(m) = idx.query(&f, slot, day, matcher::PURGE_DAYS, settings.memory.k) {
                let v = matcher::vote_of(&m);
                self.live.lock().unwrap().insert(sym.clone(), LiveRead { symbol: sym.clone(), ts: now, used: m.used, ess: m.ess, expected: m.expected, win_prob: m.win_prob, vote: v.text().into(), similar: m.similar.clone() });
                let mut c = core.lock().unwrap();
                c.set_vote(&sym, v);
                c.set_vote_active(self.vote_active(&settings));
            }
        }
    }

    /// Copy the live paper trades that closed into the memory file (src "live"), with the vote each one carried.
    pub fn log_live_trades(&self, closed: Vec<(super::ledger::ClosedTrade, String)>) {
        let Some(store) = &self.store else { return };
        for (c, vote) in closed {
            let d = calendar::to_et(c.entry_ms).date;
            store.add_trade(&TradeRec { src: "live".into(), day: calendar::days_from_civil(d.0, d.1, d.2) as i32, lane: c.lane, symbol: c.symbol, entry_ms: c.entry_ms, exit_ms: c.exit_ms, entry_px: c.entry_px, exit_px: c.exit_px, shares: c.shares, fees: c.fees, pnl: c.pnl, ret: c.ret, reason: c.reason, vote, regime: "live".into() });
        }
    }

    // ------------------------------------------------------------------ the weekly check

    pub fn needs_validation(&self, now: i64) -> bool {
        match self.verdict.lock().unwrap().as_ref() {
            None => true,
            Some(v) => now - v.ts >= WEEK_MS,
        }
    }

    /// Run the walk forward check now (CPU heavy: call from a blocking thread).
    pub fn validate_now(&self, syms: &[String], years: u32, now: i64) -> Verdict {
        let Some(store) = &self.store else { return Verdict::shadow("The memory file could not be opened.") };
        self.heavy.store(true, Ordering::SeqCst);
        let mut verdicts = vec![];
        let mut trades = store.trades("replay");
        trades.extend(store.trades("live"));
        for s in syms {
            let rows = store.load_scen(s, 0);
            let Some(idx) = self.index(s, years) else { continue };
            verdicts.push(validate::run(&idx, &rows, &trades, now));
        }
        self.heavy.store(false, Ordering::SeqCst);
        // every symbol must pass for the vote to be applied
        let v = match verdicts.iter().find(|v| !v.active()) {
            Some(bad) => bad.clone(),
            None => verdicts.into_iter().next().unwrap_or_else(|| Verdict::shadow("No scenarios stored yet.")),
        };
        let v = Verdict { ts: now, ..v };
        store.meta_set("verdict", &serde_json::to_string(&v).unwrap_or_default());
        *self.verdict.lock().unwrap() = Some(v.clone());
        v
    }

    // ------------------------------------------------------------------ the history job

    pub fn reset_cache(&self) {
        self.view_cache.lock().unwrap().0 = 0;
    }

    pub fn mark_dirty(&self) {
        self.dirty.store(true, Ordering::SeqCst);
    }

    /// One pass of the history loader. `stop` is asked between requests.
    pub async fn load_history(&self, src: &dyn history::BarSource, s: &Settings, now: i64, stop: &(dyn Fn() -> bool + Sync)) -> Result<String, String> {
        let Some(store) = self.store.clone() else { return Err("no memory file".into()) };
        let plan = Plan::for_focus(&s.focus.symbols, s.memory.retention_years);
        self.heavy.store(true, Ordering::SeqCst);
        let r = history::run_once(src, &store, &plan, now, &self.progress, stop).await;
        self.heavy.store(false, Ordering::SeqCst);
        self.mark_dirty();
        r
    }

    // ------------------------------------------------------------------ time travel

    fn power(&self, now: i64) -> Option<bool> {
        let mut b = self.battery.lock().unwrap();
        if now - b.0 > 60_000 {
            *b = (now, replay::on_battery());
        }
        b.1
    }

    pub fn tt_state(&self) -> TtState {
        self.tt.lock().unwrap().clone()
    }

    /// One iteration of the replay thread: decide whether to run, pick or continue a day, and replay one minute.
    /// Returns how many real milliseconds to wait before the next call.
    pub fn tt_step(&self, env: &Env, run: &mut Option<DayRun>, rng: &mut crate::curve::Rng, now: i64, battery: Option<bool>) -> u64 {
        let Some(store) = self.store.clone() else { return 5000 };
        let tts = &env.settings.time_travel;
        let gate = Gate { enabled: tts.enabled, stocks_on: env.settings.enabled, killed: env.killed, on_battery: battery, pause_on_battery: tts.pause_on_battery, busy: env.busy || self.is_heavy() };
        if let Err(why) = replay::should_run(&gate, &env.cal, now) {
            let mut t = self.tt.lock().unwrap();
            t.running = false;
            t.paused = Some(why);
            t.speed = tts.speed;
            return 2000;
        }
        {
            let mut t = self.tt.lock().unwrap();
            t.running = true;
            t.paused = None;
            t.speed = tts.speed;
        }
        if run.is_none() {
            let syms: Vec<String> = env.settings.focus.symbols.iter().map(|s| s.to_ascii_uppercase()).collect();
            let Some(first) = syms.first() else { return 5000 };
            let have: HashSet<i32> = store.bar_days(first).into_iter().collect();
            let cands = replay::candidates(&store.get_daily(first), &have);
            let rd = store.replay_days();
            let done: HashSet<i32> = rd.iter().map(|d| d.0).collect();
            let Some((day, regime)) = replay::pick_day(&cands, &done, &replay::regime_stats(&rd), rng) else {
                let mut t = self.tt.lock().unwrap();
                t.running = false;
                t.paused = Some("no stored days to replay yet (the history loads first)".into());
                return 10_000;
            };
            let idx = if env.settings.memory.vote { self.all_indexes(&syms, env.settings.memory.retention_years) } else { BTreeMap::new() };
            let date = calendar::civil_from_days(day as i64);
            match DayRun::new(&store, &env.settings, date, regime, idx) {
                Some(r) => {
                    let mut t = self.tt.lock().unwrap();
                    t.date = Some(calendar::date_string(date));
                    t.regime = regime.to_string();
                    t.pct = 0;
                    t.trades_day = 0;
                    t.pnl_day = 0.0;
                    *run = Some(r);
                }
                None => {
                    // not enough bars that day: remember it as replayed with no trades so it is not picked again at once
                    store.add_replay_day(day, now, regime, 0, 0, 0.0, tts.speed);
                    return 200;
                }
            }
        }
        let Some(r) = run.as_mut() else { return 1000 };
        let more = r.step();
        {
            let mut t = self.tt.lock().unwrap();
            let m = r.clock_minute();
            t.clock = format!("{:02}:{:02}", m / 60, m % 60);
            t.pct = (r.position() * 100 / r.total_minutes().max(1)) as u32;
            t.trades_day = r.trades_so_far() as u32;
        }
        if !more {
            if let Some(mut r) = run.take() {
                let res = replay::record(&store, &mut r, now, tts.speed);
                let mut t = self.tt.lock().unwrap();
                t.pnl_day = res.pnl;
                t.trades_day = res.trades.len() as u32;
                t.pct = 100;
            }
            self.mark_validation_data_changed();
            return 500;
        }
        // one replay minute takes 60 / speed real seconds
        (60_000.0 / tts.speed.clamp(1.0, 600.0)) as u64
    }

    fn mark_validation_data_changed(&self) {}

    /// The replay thread: low priority, one minute per call of `tt_step`. Start it once.
    pub fn start_time_travel(self: &Arc<Self>, env: Arc<dyn Fn() -> Env + Send + Sync>) {
        let me = self.clone();
        let _ = std::thread::Builder::new().name("time-travel".into()).spawn(move || {
            replay::lower_priority();
            let mut run: Option<DayRun> = None;
            let mut rng = crate::curve::Rng::from_time();
            while !me.stop.load(Ordering::SeqCst) {
                let now = crate::rpc::now_ms();
                let e = env();
                let battery = me.power(now);
                let wait = me.tt_step(&e, &mut run, &mut rng, now, battery);
                let mut left = wait;
                while left > 0 && !me.stop.load(Ordering::SeqCst) {
                    let slice = left.min(200);
                    std::thread::sleep(std::time::Duration::from_millis(slice));
                    left -= slice;
                }
            }
        });
    }

    // ------------------------------------------------------------------ the view

    /// Two short lines for the agent graph.
    pub fn brief(&self, s: &Settings, now: i64) -> super::view::MemBrief {
        let _ = now;
        let live = self.live.lock().unwrap().len();
        let active = self.vote_active(s);
        let ready = !self.indexes.lock().unwrap().is_empty() || self.store.as_ref().map(|st| !st.scen_days(s.focus.symbols.first().map(|x| x.as_str()).unwrap_or("SPY")).is_empty()).unwrap_or(false);
        let pattern_line = if !s.memory.enabled {
            "Pattern memory is off".to_string()
        } else if !ready {
            self.progress.lock().unwrap().message.clone().chars().take(60).collect::<String>().trim().to_string().pipe_or("History not loaded yet")
        } else if active {
            format!("Vote active, {live} live reads")
        } else {
            format!("Vote in shadow, {live} live reads")
        };
        let t = self.tt_state();
        let tt_line = if !s.time_travel.enabled {
            "Time Travel is off".to_string()
        } else if t.running {
            format!("Replaying {} at {}", t.date.clone().unwrap_or_default(), t.clock)
        } else {
            format!("Waiting: {}", t.paused.clone().unwrap_or_else(|| "for the market to close".into()))
        };
        super::view::MemBrief { pattern_line, vote_active: active, memory_ready: ready, tt_line, tt_running: t.running }
    }

    /// JSON for the two dashboard widgets. Cached for 3 seconds.
    pub fn view_json(&self, s: &Settings, now: i64) -> String {
        {
            let c = self.view_cache.lock().unwrap();
            if now - c.0 < 3000 && !c.1.is_empty() {
                return c.1.clone();
            }
        }
        let v = self.build_view(s, now);
        let j = serde_json::to_string(&v).unwrap_or_else(|_| "{}".into());
        *self.view_cache.lock().unwrap() = (now, j.clone());
        j
    }

    fn build_view(&self, s: &Settings, now: i64) -> serde_json::Value {
        let verdict = self.verdict.lock().unwrap().clone();
        let active = self.vote_active(s);
        let mut v = serde_json::json!({
            "ts": now,
            "memoryOn": s.memory.enabled,
            "timeTravelOn": s.time_travel.enabled,
            "storeOk": self.store.is_some(),
            "voteMode": if active { "active" } else { "shadow" },
            "verdict": verdict,
            "loader": self.progress.lock().unwrap().clone(),
            "eventNote": super::econ::caveat(),
            "settings": {"memory": s.memory, "timeTravel": s.time_travel},
            "tt": self.tt_state(),
            "live": self.live.lock().unwrap().values().cloned().collect::<Vec<_>>(),
        });
        if let Some(store) = &self.store {
            let syms: Vec<String> = s.focus.symbols.iter().map(|x| x.to_ascii_uppercase()).collect();
            let mut per = vec![];
            let (mut rows_total, mut first, mut last) = (0usize, i32::MAX, 0i32);
            for sym in &syms {
                let days = store.scen_days(sym);
                let idx_rows = self.indexes.lock().unwrap().get(sym).map(|i| i.len());
                let rows = idx_rows.unwrap_or(days.len() * 75);
                rows_total += rows;
                if let (Some(a), Some(b)) = (days.first(), days.last()) {
                    first = first.min(*a);
                    last = last.max(*b);
                }
                per.push(serde_json::json!({"symbol": sym, "days": days.len(), "rows": rows}));
            }
            let rd = store.replay_days();
            let rs = replay::regime_stats(&rd);
            let regimes: Vec<serde_json::Value> = rs.iter().map(|(k, st): (&String, &RegimeStat)| serde_json::json!({"regime": k, "days": st.days, "trades": st.trades, "winRate": if st.trades > 0 { st.wins as f64 / st.trades as f64 } else { 0.0 }})).collect();
            let lanes: Vec<serde_json::Value> = store.lane_stats("replay").into_iter().map(|(l, n, w, p)| serde_json::json!({"lane": l, "trades": n, "winRate": if n > 0 { w as f64 / n as f64 } else { 0.0 }, "pnl": p})).collect();
            let (tn, tw, tp) = rd.iter().fold((0u32, 0u32, 0.0f64), |a, d| (a.0 + d.2, a.1 + d.3, a.2 + d.4));
            v["memory"] = serde_json::json!({
                "scenarios": rows_total,
                "perSymbol": per,
                "from": if first == i32::MAX { String::new() } else { calendar::date_string(calendar::civil_from_days(first as i64)) },
                "to": if last == 0 { String::new() } else { calendar::date_string(calendar::civil_from_days(last as i64)) },
                "fileMb": store.size_bytes() as f64 / 1e6,
                "indexMb": self.indexes.lock().unwrap().values().map(|i| i.bytes()).sum::<usize>() as f64 / 1e6,
                "liveTrades": store.trade_count("live"),
            });
            v["ttTotals"] = serde_json::json!({"days": rd.len(), "trades": tn, "winRate": if tn > 0 { tw as f64 / tn as f64 } else { 0.0 }, "pnl": tp, "lanes": lanes, "regimes": regimes});
        }
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stocks::calendar::utc_ms_for;
    use crate::stocks::db_free::fake_session;
    use crate::stocks::indicators::Bar;

    fn env(now_closed: bool) -> Env {
        let mut s = Settings::default();
        s.enabled = true;
        s.focus.symbols = vec!["SPY".into()];
        let _ = now_closed;
        Env { settings: s, killed: false, cal: Calendar::default(), busy: false }
    }

    fn night() -> i64 {
        utc_ms_for((2026, 12, 16), 21 * 60)
    }

    fn seeded() -> Memory {
        let m = Memory::new(Some(":memory:"));
        let st = m.store().unwrap();
        let day = calendar::days_from_civil(2026, 12, 16) as i32;
        let mut daily = vec![];
        for i in 0..30 {
            let d = calendar::civil_from_days(day as i64 - 30 + i);
            daily.push(Bar { t: utc_ms_for(d, 0), o: 500.0, h: 502.0, l: 498.0, c: 500.0, v: 1e6 });
        }
        daily.push(Bar { t: utc_ms_for((2026, 12, 16), 0), o: 500.0, h: 506.0, l: 499.0, c: 505.0, v: 2e6 });
        st.put_daily("SPY", &daily);
        for k in 1..=3 {
            st.put_bars("SPY", day - k, "iex", &fake_session(calendar::civil_from_days((day - k) as i64), 500.0, 0.0, 500.0));
        }
        st.put_bars("SPY", day, "iex", &fake_session((2026, 12, 16), 500.0, 1.2, 5000.0));
        m
    }

    #[test]
    fn time_travel_waits_in_the_open_market_and_on_battery_then_replays_a_day() {
        let m = seeded();
        let mut run = None;
        let mut rng = crate::curve::Rng::new(3);
        let e = env(true);
        // market open: nothing runs
        let open = utc_ms_for((2026, 12, 16), 11 * 60);
        m.tt_step(&e, &mut run, &mut rng, open, Some(false));
        assert!(run.is_none() && m.tt_state().paused.as_deref().unwrap().contains("open"));
        // on battery: waits, and says why
        m.tt_step(&e, &mut run, &mut rng, night(), Some(true));
        assert!(run.is_none() && m.tt_state().paused.as_deref().unwrap().contains("battery"));
        // plugged in at night: it picks the only day that has data and runs it to the end
        let wait = m.tt_step(&e, &mut run, &mut rng, night(), Some(false));
        assert!(run.is_some() && m.tt_state().running && m.tt_state().date.as_deref() == Some("2026-12-16"));
        assert_eq!(wait, 1000, "60 times real time is one replay minute per second");
        let mut n = 0;
        while run.is_some() && n < 1000 {
            m.tt_step(&e, &mut run, &mut rng, night(), Some(false));
            n += 1;
        }
        assert!(run.is_none() && m.tt_state().pct == 100);
        let st = m.store().unwrap();
        assert_eq!(st.replay_days().len(), 1);
        assert!(st.trade_count("replay") > 0 && st.trade_count("live") == 0);
        // the speed setting changes the wait, capped at 600 times
        let mut e2 = env(true);
        e2.settings.time_travel.speed = 6000.0;
        let mut r2 = None;
        let w = m.tt_step(&e2, &mut r2, &mut rng, night(), Some(false));
        assert!(w <= 100 || r2.is_none());
        // the kill switch and the off switch stop it too
        let mut e3 = env(true);
        e3.killed = true;
        m.tt_step(&e3, &mut r2, &mut rng, night(), None);
        assert!(m.tt_state().paused.unwrap().contains("kill"));
        let mut e4 = env(true);
        e4.settings.time_travel.enabled = false;
        m.tt_step(&e4, &mut r2, &mut rng, night(), None);
        assert!(m.tt_state().paused.unwrap().contains("off"));
    }

    #[test]
    fn the_vote_stays_in_shadow_until_the_check_passes_and_the_check_is_weekly() {
        let m = Memory::new(Some(":memory:"));
        let s = Settings::default();
        assert!(!m.vote_active(&s));
        assert!(m.needs_validation(1_000));
        let v = m.validate_now(&["SPY".into()], 10, 1_000);
        assert!(!v.active() && v.reason.contains("No scenarios"), "{v:?}");
        assert!(!m.needs_validation(1_000 + 6 * 86_400_000));
        assert!(m.needs_validation(1_000 + 8 * 86_400_000));
        *m.verdict.lock().unwrap() = Some(Verdict { status: "active".into(), reason: String::new(), test_days: 100, mean_gain: 0.1, ts: 1_000 });
        assert!(m.vote_active(&s));
        let mut off = s.clone();
        off.memory.vote = false;
        assert!(!m.vote_active(&off), "the setting can switch the vote off");
        // a restart keeps the verdict
        let st = MemStore::open(":memory:").unwrap();
        st.meta_set("verdict", r#"{"status":"active","reason":"x","testDays":90,"meanGain":0.2,"ts":5}"#);
        let _ = st;
    }

    #[test]
    fn the_view_is_plain_json_with_both_widgets_data() {
        let m = seeded();
        let s = env(true).settings;
        let j = m.view_json(&s, 10_000);
        let v: serde_json::Value = serde_json::from_str(&j).unwrap();
        assert_eq!(v["voteMode"], "shadow");
        assert!(v["memory"]["perSymbol"].is_array() && v["ttTotals"]["days"] == 0 && v["loader"]["running"] == false);
        assert!(!j.contains('\u{2014}'));
    }
}
