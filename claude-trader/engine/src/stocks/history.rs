//! Pattern memory, step zero: load years of history from the broker's free data and turn it into scenarios.
//! It runs in the background when the market is closed and the laptop is idle, in small resumable chunks, newest first, and the
//! broker client already keeps it under the free request limit. Every stored day records which data feed it came from (the one
//! exchange feed shows only a few percent of the volume, so the feeds are never mixed inside one relative volume figure).

use super::alpaca::Client;
use super::calendar::{self, Date};
use super::features::{self, bar_date};
use super::indicators::Bar;
use super::replay::{SECTORS, VIX_PROXY};
use super::store::MemStore;
use async_trait::async_trait;
use serde::Serialize;
use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex};

/// Trading days fetched per request for one symbol (about 8000 one minute bars, under the page size of 10000).
pub const CHUNK_DAYS: i64 = 20;
/// Context funds and large companies (daily bars only).
pub const MEGA: [&str; 8] = ["AAPL", "MSFT", "NVDA", "AMZN", "META", "GOOGL", "TSLA", "JPM"];

#[async_trait]
pub trait BarSource: Send + Sync {
    /// Bars of one symbol between two instants. `feed` is "sip" or "iex". Errors are plain text.
    async fn bars(&self, sym: &str, timeframe: &str, start_ms: i64, end_ms: i64, feed: &str) -> Result<Vec<Bar>, String>;
}

fn iso(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms).map(|d| d.format("%Y-%m-%dT%H:%M:%SZ").to_string()).unwrap_or_default()
}

#[async_trait]
impl BarSource for Client {
    async fn bars(&self, sym: &str, timeframe: &str, start_ms: i64, end_ms: i64, feed: &str) -> Result<Vec<Bar>, String> {
        let m = self.bars_feed(&[sym.to_string()], timeframe, &iso(start_ms), Some(&iso(end_ms)), 12, feed).await?;
        Ok(m.into_values().next().unwrap_or_default())
    }
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    pub phase: String,
    pub running: bool,
    pub done: u32,
    pub total: u32,
    pub feed: String,
    pub message: String,
    pub last_ts: i64,
}

pub type SharedProgress = Arc<Mutex<Progress>>;

fn set(p: &SharedProgress, f: impl FnOnce(&mut Progress)) {
    f(&mut p.lock().unwrap());
}

/// Weekdays that are trading days by the built in rules, from `from` to `to` inclusive (day numbers).
pub fn trading_days(from: i32, to: i32) -> Vec<i32> {
    (from..=to).filter(|d| calendar::rule_hours(calendar::civil_from_days(*d as i64)).is_some()).collect()
}

fn day_of(d: Date) -> i32 {
    calendar::days_from_civil(d.0, d.1, d.2) as i32
}

pub struct Plan {
    pub minute_symbols: Vec<String>,
    pub daily_symbols: Vec<String>,
    pub years: u32,
}

impl Plan {
    pub fn for_focus(focus: &[String], years: u32) -> Plan {
        let mut daily: Vec<String> = focus.iter().map(|s| s.to_ascii_uppercase()).collect();
        for s in SECTORS.iter().chain(MEGA.iter()).chain(["IWM", "DIA", VIX_PROXY].iter()) {
            if !daily.iter().any(|d| d == s) {
                daily.push(s.to_string());
            }
        }
        Plan { minute_symbols: focus.iter().map(|s| s.to_ascii_uppercase()).collect(), daily_symbols: daily, years }
    }
}

async fn fetch(src: &dyn BarSource, store: &MemStore, sym: &str, tf: &str, start: i64, end: i64) -> Result<(Vec<Bar>, String), String> {
    // the all exchange feed first (older than 15 minutes is allowed on the free plan, as far as known); the one exchange feed if refused
    let prefer = store.meta_get("feed").unwrap_or_else(|| "sip".into());
    let order: Vec<&str> = if prefer == "iex" { vec!["iex"] } else { vec!["sip", "iex"] };
    let mut last = String::new();
    for f in order {
        match src.bars(sym, tf, start, end, f).await {
            Ok(b) => {
                store.meta_set("feed", f);
                return Ok((b, f.to_string()));
            }
            // only a refusal of the plan (the answer for a feed the account may not read) moves on to the other feed;
            // a busy server or a bad connection is returned so it is tried again later, without giving up the better feed
            Err(e) => {
                let refused = e.contains("did not accept") || e.contains("refused");
                last = e;
                if !refused {
                    break;
                }
            }
        }
    }
    Err(last)
}

/// Step 1: daily bars of every context symbol, extended to yesterday.
pub async fn load_daily(src: &dyn BarSource, store: &MemStore, plan: &Plan, now: i64, progress: &SharedProgress, stop: &(dyn Fn() -> bool + Sync)) -> Result<(), String> {
    let end = now - 20 * 60_000;
    let total = plan.daily_symbols.len() as u32;
    for (i, sym) in plan.daily_symbols.iter().enumerate() {
        if stop() {
            return Err("paused".into());
        }
        set(progress, |p| {
            p.phase = "daily".into();
            p.done = i as u32;
            p.total = total;
            p.message = format!("Reading daily history of {sym}.");
        });
        let mut have = store.get_daily(sym);
        let start = match have.last() {
            Some(b) if now - b.t < 86_400_000 => continue, // already current
            Some(b) => b.t - 5 * 86_400_000,
            None => now - plan.years as i64 * 366 * 86_400_000,
        };
        let (new, _) = fetch(src, store, sym, "1Day", start, end).await.map_err(|e| format!("{sym}: {e}"))?;
        have.retain(|b| new.first().map(|f| b.t < f.t).unwrap_or(true));
        have.extend(new);
        store.put_daily(sym, &have);
    }
    set(progress, |p| p.done = total);
    Ok(())
}

/// Step 2: one minute bars of the focus symbols, newest chunk first, resumable.
pub async fn load_minutes(src: &dyn BarSource, store: &MemStore, plan: &Plan, now: i64, progress: &SharedProgress, stop: &(dyn Fn() -> bool + Sync)) -> Result<u32, String> {
    let today = calendar::to_et(now).date;
    // today counts once the session is over by 25 minutes (the free all exchange data is 15 minutes late)
    let last_day = if calendar::to_et(now).minute >= calendar::CLOSE_MIN + 25 && calendar::rule_hours(today).is_some() { day_of(today) } else { day_of(today) - 1 };
    let first_day = last_day - (plan.years as i32 * 366);
    let all = trading_days(first_day, last_day);
    let chunks: Vec<&[i32]> = all.rchunks(CHUNK_DAYS as usize).collect();
    let total = (chunks.len() * plan.minute_symbols.len()) as u32;
    let mut done = 0u32;
    let mut requests = 0u32;
    for sym in &plan.minute_symbols {
        let stored: std::collections::HashSet<i32> = store.bar_days(sym).into_iter().collect();
        for ch in &chunks {
            done += 1;
            let (a, b) = (ch[0], ch[ch.len() - 1]);
            let key = format!("chunk:{sym}:{a}");
            let recent = b >= last_day - 5;
            if (store.meta_get(&key).is_some() && !recent) || ch.iter().all(|d| stored.contains(d)) {
                continue;
            }
            if stop() {
                return Err("paused".into());
            }
            set(progress, |p| {
                p.phase = "minutes".into();
                p.done = done;
                p.total = total;
                p.message = format!("Reading one minute bars of {sym} for {} to {}.", calendar::date_string(calendar::civil_from_days(a as i64)), calendar::date_string(calendar::civil_from_days(b as i64)));
            });
            let start = calendar::utc_ms_for(calendar::civil_from_days(a as i64), 4 * 60);
            let end = (calendar::utc_ms_for(calendar::civil_from_days(b as i64), 20 * 60)).min(now - 20 * 60_000);
            let (bars, feed) = fetch(src, store, sym, "1Min", start, end).await.map_err(|e| format!("{sym}: {e}"))?;
            requests += 1;
            let mut by_day: BTreeMap<i32, Vec<Bar>> = BTreeMap::new();
            for bar in bars {
                let et = calendar::to_et(bar.t);
                // regular session only
                if et.minute < calendar::OPEN_MIN || et.minute >= calendar::CLOSE_MIN {
                    continue;
                }
                by_day.entry(day_of(et.date)).or_default().push(bar);
            }
            for (d, v) in by_day {
                if v.len() >= 100 {
                    store.put_bars(sym, d, &feed, &v);
                }
            }
            if !recent {
                store.meta_set(&key, "1");
            }
            set(progress, |p| p.feed = feed);
        }
    }
    Ok(requests)
}

/// Step 3: scenarios for every stored day that has none. Pure CPU, no network.
pub fn build_scenarios(store: &MemStore, plan: &Plan, progress: &SharedProgress, stop: &(dyn Fn() -> bool + Sync)) -> u32 {
    let sectors: Vec<Vec<Bar>> = SECTORS.iter().map(|s| store.get_daily(s)).collect();
    let sec_refs: Vec<&[Bar]> = sectors.iter().map(|v| v.as_slice()).collect();
    let vix = store.get_daily(VIX_PROXY);
    let mut built = 0;
    for sym in &plan.minute_symbols {
        let daily = store.get_daily(sym);
        let have: std::collections::HashSet<i32> = store.scen_days(sym).into_iter().collect();
        let days = store.bar_days(sym);
        let mut prior: VecDeque<Vec<Bar>> = VecDeque::new();
        for (n, d) in days.iter().enumerate() {
            let Some(bars) = store.get_bars(sym, *d) else { continue };
            if !have.contains(d) {
                if stop() {
                    return built;
                }
                set(progress, |p| {
                    p.phase = "scenarios".into();
                    p.done = n as u32;
                    p.total = days.len() as u32;
                    p.message = format!("Building scenarios for {sym}.");
                });
                let refs: Vec<&[Bar]> = prior.iter().map(|v| v.as_slice()).collect();
                let date = calendar::civil_from_days(*d as i64);
                let ctx = features::context_for(date, &daily, &sec_refs, if vix.is_empty() { None } else { Some(&vix) }, features::profile_from_days(&refs));
                let rows = features::build_day(&bars, &ctx);
                if !rows.is_empty() {
                    store.put_scen(sym, *d, &store.bar_feed(sym, *d).unwrap_or_default(), &rows);
                    built += 1;
                }
            }
            prior.push_back(bars);
            if prior.len() > 10 {
                prior.pop_front();
            }
        }
    }
    built
}

/// Delete data older than the retention setting.
pub fn apply_retention(store: &MemStore, years: u32, now: i64) -> usize {
    let cut = day_of(calendar::to_et(now).date) - years as i32 * 366;
    store.prune(cut)
}

/// The whole job, one pass. Safe to call again and again: it only does what is missing.
pub async fn run_once(src: &dyn BarSource, store: &MemStore, plan: &Plan, now: i64, progress: &SharedProgress, stop: &(dyn Fn() -> bool + Sync)) -> Result<String, String> {
    set(progress, |p| {
        p.running = true;
        p.message = "Starting.".into();
    });
    let r = async {
        load_daily(src, store, plan, now, progress, stop).await?;
        let req = load_minutes(src, store, plan, now, progress, stop).await?;
        let built = build_scenarios(store, plan, progress, stop);
        let cut = apply_retention(store, plan.years, now);
        Ok::<String, String>(format!("{req} requests, {built} days of scenarios built, {cut} old rows removed."))
    }
    .await;
    set(progress, |p| {
        p.running = false;
        p.last_ts = now;
        p.message = match &r {
            Ok(m) => format!("Up to date. {m}"),
            Err(e) => format!("Stopped: {e}"),
        };
    });
    r
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stocks::calendar::utc_ms_for;
    use crate::stocks::db_free::fake_session;
    use std::sync::atomic::{AtomicU32, Ordering};

    /// Serves a fake session for every trading day in the asked range, and a daily bar per day.
    struct Fake {
        calls: AtomicU32,
        sip_allowed: bool,
        feeds: Mutex<Vec<String>>,
    }

    #[async_trait]
    impl BarSource for Fake {
        async fn bars(&self, sym: &str, tf: &str, start: i64, end: i64, feed: &str) -> Result<Vec<Bar>, String> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.feeds.lock().unwrap().push(feed.to_string());
            if feed == "sip" && !self.sip_allowed {
                return Err("Alpaca refused: the plan does not allow that feed".into());
            }
            let (a, b) = (calendar::to_et(start).days as i32, calendar::to_et(end).days as i32);
            let mut out = vec![];
            for d in trading_days(a, b) {
                let date = calendar::civil_from_days(d as i64);
                if tf == "1Day" {
                    let px = 400.0 + (d % 50) as f64;
                    out.push(Bar { t: utc_ms_for(date, 0), o: px, h: px + 2.0, l: px - 2.0, c: px + (d % 3) as f64 - 1.0, v: 1e6 });
                } else {
                    let _ = sym;
                    out.extend(fake_session(date, 400.0 + (d % 50) as f64, 0.1, 1000.0));
                }
            }
            Ok(out)
        }
    }

    fn now() -> i64 {
        utc_ms_for((2026, 12, 16), 20 * 60)
    }

    fn plan() -> Plan {
        Plan { minute_symbols: vec!["SPY".into()], daily_symbols: vec!["SPY".into(), "XLK".into(), "VIXY".into()], years: 1 }
    }

    #[tokio::test]
    async fn it_loads_resumes_and_builds_scenarios() {
        let store = MemStore::open(":memory:").unwrap();
        let src = Fake { calls: AtomicU32::new(0), sip_allowed: true, feeds: Mutex::new(vec![]) };
        let prog: SharedProgress = Default::default();
        let msg = run_once(&src, &store, &plan(), now(), &prog, &|| false).await.unwrap();
        assert!(msg.contains("scenarios built"), "{msg}");
        let days = store.bar_days("SPY");
        assert!(days.len() > 240 && days.len() < 270, "{}", days.len());
        assert_eq!(store.scen_days("SPY").len(), days.len());
        assert!(!store.get_daily("XLK").is_empty() && !store.get_daily("VIXY").is_empty());
        assert!(!prog.lock().unwrap().running);
        // a second run only touches the recent chunk and daily bars that are not current
        let before = src.calls.load(Ordering::SeqCst);
        run_once(&src, &store, &plan(), now(), &prog, &|| false).await.unwrap();
        let again = src.calls.load(Ordering::SeqCst) - before;
        assert!(again <= 2, "resumed run made {again} requests");
        assert_eq!(store.scen_days("SPY").len(), days.len());
    }

    #[tokio::test]
    async fn it_falls_back_to_the_one_exchange_feed_and_remembers_it() {
        let store = MemStore::open(":memory:").unwrap();
        let src = Fake { calls: AtomicU32::new(0), sip_allowed: false, feeds: Mutex::new(vec![]) };
        run_once(&src, &store, &plan(), now(), &Default::default(), &|| false).await.unwrap();
        assert_eq!(store.meta_get("feed").as_deref(), Some("iex"));
        let feeds = src.feeds.lock().unwrap().clone();
        assert_eq!(feeds.iter().filter(|f| *f == "sip").count(), 1, "the refused feed is tried once, not on every request");
    }

    #[tokio::test]
    async fn a_busy_server_does_not_switch_the_feed_for_good() {
        struct Busy;
        #[async_trait]
        impl BarSource for Busy {
            async fn bars(&self, _: &str, _: &str, _: i64, _: i64, _: &str) -> Result<Vec<Bar>, String> {
                Err("Alpaca says too many requests. The app will slow down.".into())
            }
        }
        let store = MemStore::open(":memory:").unwrap();
        let r = run_once(&Busy, &store, &plan(), now(), &Default::default(), &|| false).await;
        assert!(r.is_err());
        assert_eq!(store.meta_get("feed"), None, "a 429 must not make the one exchange feed permanent");
    }

    #[tokio::test]
    async fn it_stops_when_asked_and_picks_up_later() {
        let store = MemStore::open(":memory:").unwrap();
        let src = Fake { calls: AtomicU32::new(0), sip_allowed: true, feeds: Mutex::new(vec![]) };
        let n = AtomicU32::new(0);
        let stop = || n.fetch_add(1, Ordering::SeqCst) > 6;
        let r = run_once(&src, &store, &plan(), now(), &Default::default(), &stop).await;
        assert!(r.is_err());
        let partial = store.bar_days("SPY").len();
        assert!(partial < 240);
        run_once(&src, &store, &plan(), now(), &Default::default(), &|| false).await.unwrap();
        assert!(store.bar_days("SPY").len() > 240);
    }

    #[test]
    fn retention_removes_old_days() {
        let store = MemStore::open(":memory:").unwrap();
        let d_old = day_of((2020, 1, 6));
        let d_new = day_of((2026, 12, 15));
        store.put_bars("SPY", d_old, "iex", &fake_session((2020, 1, 6), 300.0, 0.0, 10.0));
        store.put_bars("SPY", d_new, "iex", &fake_session((2026, 12, 15), 500.0, 0.0, 10.0));
        assert_eq!(apply_retention(&store, 3, now()), 1);
        assert_eq!(store.bar_days("SPY"), vec![d_new]);
    }

    #[test]
    fn the_plan_covers_sectors_indexes_mega_caps_and_the_fear_gauge() {
        let p = Plan::for_focus(&["spy".into(), "QQQ".into()], 10);
        assert_eq!(p.minute_symbols, vec!["SPY", "QQQ"]);
        for s in ["XLK", "XLC", "IWM", "DIA", "NVDA", "VIXY", "SPY"] {
            assert!(p.daily_symbols.iter().any(|x| x == s), "{s}");
        }
        assert_eq!(p.daily_symbols.iter().filter(|x| *x == "SPY").count(), 1);
    }
}
