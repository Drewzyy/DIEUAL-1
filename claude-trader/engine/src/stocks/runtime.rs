//! The stock venue task: one data connection while the market is about to open or open, plus slow news pollers.
//! Outside the session it sleeps (no connection, almost no work). Every number it trades on comes from `core`, which is tested
//! without a network. Nothing here submits an order: fills are simulated in `core`.

use super::alpaca::{self, Client, NewsItem, WsMsg};
use super::calendar::{self, Date};
use super::core::{Core, ViewCtx};
use super::edgar::{self, Edgar};
use super::finnhub::Finnhub;
use super::http::Http;
use super::indicators::{self as ind, Bar};
use super::ledger::{ExitReason, Quote};
use super::news;
use super::scanner::{self, Candidate};
use super::secrets::StockSecrets;
use super::settings::{self, Settings};
use crate::db::Db;
use crate::events::{AgentId, EngineEvent};
use crate::hub::Hub;
use crate::net::{connect_wss, mask};
use crate::rpc::now_ms;
use futures_util::{SinkExt, StreamExt};
use std::collections::{BTreeMap, HashSet};
use std::sync::{Arc, Mutex};
use tokio::sync::{watch, Notify};
use tokio_tungstenite::tungstenite::Message;

pub struct StocksEngine {
    core: Mutex<Core>,
    db: Arc<Db>,
    hub: Arc<Hub>,
    secrets: Arc<StockSecrets>,
    http: Arc<dyn Http>,
    reload: Notify,
    run: Mutex<RunState>,
    /// Pattern memory and Time Travel.
    pub mem: Arc<super::memory::Memory>,
}

#[derive(Default)]
struct RunState {
    connected: bool,
    status: String,
    prepared: Option<Date>,
    rescanned: Option<Date>,
    cik: BTreeMap<String, String>,
    seen_filings: HashSet<String>,
}

fn json_merge(a: &mut serde_json::Value, b: &serde_json::Value) {
    match (a, b) {
        (serde_json::Value::Object(x), serde_json::Value::Object(y)) => {
            for (k, v) in y {
                json_merge(x.entry(k.clone()).or_insert(serde_json::Value::Null), v);
            }
        }
        (a, b) => *a = b.clone(),
    }
}

/// Plain limits for the numbers a person can change.
pub fn validate(s: &Settings) -> Result<(), String> {
    let chk = |ok: bool, m: &str| if ok { Ok(()) } else { Err(m.to_string()) };
    chk((100.0..=10_000_000.0).contains(&s.start_cash), "Starting money must be between 100 and 10,000,000 dollars.")?;
    chk((0.5..=50.0).contains(&s.size_pct), "Position size must be between 0.5 and 50 percent of the account.")?;
    chk((0.05..=5.0).contains(&s.risk_pct), "Risk per trade must be between 0.05 and 5 percent.")?;
    chk((0.1..=50.0).contains(&s.daily_loss_pct), "The daily loss limit must be between 0.1 and 50 percent.")?;
    chk((1..=20).contains(&s.max_open_per_lane) && (1..=100).contains(&s.max_open_total), "The open position limits are out of range.")?;
    chk((5.0..=100.0).contains(&s.max_symbol_pct), "The most money in one symbol must be between 5 and 100 percent of the account.")?;
    chk(!s.focus.symbols.is_empty() && s.focus.symbols.len() <= 10 && s.focus.symbols.iter().all(|x| !x.is_empty() && x.len() <= 6 && x.chars().all(|c| c.is_ascii_alphabetic())), "The focus list needs 1 to 10 ticker symbols (letters only).")?;
    chk((0.1..=1.0).contains(&s.focus.other_size_mult), "The size of non focus names must be between 0.1 and 1 times the normal size.")?;
    chk((1..=30).contains(&s.flatten_minutes_before_close), "Flatten between 1 and 30 minutes before the close.")?;
    chk(s.fees.sec_per_million >= 0.0 && s.fees.sec_per_million < 100.0 && s.fees.taf_per_share >= 0.0 && s.fees.taf_per_share < 0.01 && s.fees.taf_cap >= 0.0, "The fee numbers are out of range.")?;
    chk(s.slip.core_etf_bps >= 0.0 && s.slip.other_bps < 200.0 && s.slip.participation > 0.0 && s.slip.participation <= 1.0 && s.slip.stale_secs >= 5, "The fill realism numbers are out of range.")?;
    chk((1.0..=600.0).contains(&s.time_travel.speed), "Time Travel speed must be between 1 and 600 times real time.")?;
    super::extended::validate(&s.extended_hours)?;
    chk((1..=15).contains(&s.memory.retention_years), "Pattern memory keeps between 1 and 15 years of history.")?;
    chk((10..=200).contains(&s.memory.k), "The number of similar days must be between 10 and 200.")?;
    Ok(())
}

impl StocksEngine {
    pub fn new(db: Arc<Db>, hub: Arc<Hub>, secrets: Arc<StockSecrets>, http: Arc<dyn Http>) -> Arc<StocksEngine> {
        Self::with_memory(db, hub, secrets, http, None)
    }

    /// `memory_file` is the pattern memory file (in the data folder); None keeps it in memory (tests).
    pub fn with_memory(db: Arc<Db>, hub: Arc<Hub>, secrets: Arc<StockSecrets>, http: Arc<dyn Http>, memory_file: Option<&str>) -> Arc<StocksEngine> {
        let now = now_ms();
        let core = Core::new(Settings::load(&db), Some(db.clone()), now);
        let mut core = core;
        core.set_killed(db.killed_at().is_some());
        core.enable_closed_log();
        let mem = Arc::new(super::memory::Memory::new(Some(memory_file.unwrap_or(":memory:"))));
        mem.set_db(db.clone());
        Arc::new(StocksEngine { core: Mutex::new(core), db, hub, secrets, http, reload: Notify::new(), run: Mutex::new(RunState::default()), mem })
    }

    fn ctx(&self) -> ViewCtx {
        let r = self.run.lock().unwrap();
        let st = self.secrets.status();
        ViewCtx { connected: r.connected, status: r.status.clone(), keys_saved: st.alpaca_saved, email_saved: self.db.kv_get(super::EMAIL_KEY).is_some(), finnhub_saved: st.finnhub_saved, crypto_enabled: settings::crypto_enabled(&self.db), reviewed: settings::reviewed(&self.db), mem: self.mem.brief(&self.core.lock().unwrap().settings, now_ms()) }
    }

    fn full_view(&self) -> super::view::StocksView {
        let ctx = self.ctx();
        let (mut v, settings) = {
            let c = self.core.lock().unwrap();
            (c.view(now_ms(), &ctx), c.settings.clone())
        };
        v.compare = self.mem.compare(&settings, now_ms()); // reads stored bars: outside the engine lock
        v
    }

    pub fn emit_view(&self) {
        let v = self.full_view();
        self.hub.emit(EngineEvent::Stocks(Box::new(v)));
    }

    fn say(&self, text: impl Into<String>) {
        self.run.lock().unwrap().status = text.into();
    }

    fn log(&self, text: String) {
        self.hub.log(format!("stocks: {}", mask(&text)));
    }

    /// Positions that must be sold before the app is replaced (intraday ones; swing positions are kept in the database).
    pub fn open_intraday(&self) -> usize {
        self.core.lock().unwrap().open_intraday()
    }

    pub fn flatten_for_update(&self) -> usize {
        self.core.lock().unwrap().flatten(now_ms(), ExitReason::Update, false)
    }

    pub fn kill_now(&self) {
        let mut c = self.core.lock().unwrap();
        c.set_killed(true);
        c.flatten(now_ms(), ExitReason::Kill, true);
    }

    pub fn resume_now(&self) {
        self.core.lock().unwrap().set_killed(false);
    }

    /// Hub commands that start with `stocks-`. The crypto switch is handled by the engine, which owns the crypto trader.
    pub fn command(&self, cmd: &str) -> String {
        let (name, arg) = cmd.split_once(':').unwrap_or((cmd, ""));
        let out = match name {
            "stocks-market" => match arg {
                "on" | "off" => {
                    let mut c = self.core.lock().unwrap();
                    let mut s = c.settings.clone();
                    s.enabled = arg == "on";
                    s.save(&self.db);
                    c.set_settings(s);
                    drop(c);
                    self.reload.notify_waiters();
                    format!("Stocks are now {arg}")
                }
                _ => "use on or off".into(),
            },
            "stocks-money" => match arg {
                "paper" => "Stocks use paper (pretend) money.".to_string(),
                "real" => settings::real_locked_text(settings::reviewed(&self.db)),
                _ => "use paper or real".into(),
            },
            "stocks-lane" => {
                let (lane, on) = arg.split_once(':').unwrap_or((arg, ""));
                if on != "on" && on != "off" {
                    return "use on or off".into();
                }
                let mut c = self.core.lock().unwrap();
                let mut s = c.settings.clone();
                match s.set_lane(lane, on == "on") {
                    Ok(()) => {
                        s.save(&self.db);
                        c.set_settings(s);
                        format!("{lane} is now {on}")
                    }
                    Err(e) => e,
                }
            }
            "stocks-config" => match serde_json::from_str::<serde_json::Value>(arg) {
                Ok(patch) => {
                    let mut c = self.core.lock().unwrap();
                    let mut cur = serde_json::to_value(&c.settings).unwrap_or_default();
                    json_merge(&mut cur, &patch);
                    match serde_json::from_value::<Settings>(cur) {
                        Ok(s) => match validate(&s) {
                            Ok(()) => {
                                // the starting money and the account type only change through a reset
                                let mut s = s;
                                s.start_cash = c.settings.start_cash;
                                s.account = c.settings.account;
                                s.save(&self.db);
                                c.set_settings(s);
                                self.mem.reset_cache();
                                "saved".to_string()
                            }
                            Err(e) => e,
                        },
                        Err(_) => "Those settings could not be read.".into(),
                    }
                }
                Err(_) => "Those settings could not be read.".into(),
            },
            "stocks-account" => match arg {
                "cash" | "margin" => {
                    let mut c = self.core.lock().unwrap();
                    let mut s = c.settings.clone();
                    s.account = if arg == "cash" { super::ledger::AccountKind::Cash } else { super::ledger::AccountKind::Margin };
                    s.save(&self.db);
                    c.set_settings(s);
                    format!("The stock paper account now behaves like a {arg} account.")
                }
                _ => "use cash or margin".into(),
            },
            "stocks-reset" => match arg.trim().parse::<f64>() {
                Ok(cash) if (100.0..=10_000_000.0).contains(&cash) => {
                    self.core.lock().unwrap().reset(cash, now_ms());
                    self.log(format!("paper account reset to ${cash:.0}"));
                    format!("The stock paper account was reset to ${cash:.0}.")
                }
                _ => "Type the starting money as a number between 100 and 10,000,000.".into(),
            },
            "stocks-reviewed" => {
                let n = self.core.lock().unwrap().closed_total().min(100_000);
                self.db.kv_set(settings::REVIEWED_KEY, &n.to_string());
                format!("Marked {n} stock paper trades as reviewed.")
            }
            "stocks-reload" => {
                self.secrets.clear_cache();
                self.reload.notify_waiters();
                self.run.lock().unwrap().prepared = None;
                "reloading".to_string()
            }
            "stocks-view" => {
                serde_json::to_string(&self.full_view()).unwrap_or_default()
            }
            "stocks-memory-view" => {
                let st = self.core.lock().unwrap().settings.clone();
                return self.mem.view_json(&st, now_ms());
            }
            "stocks-memory-check" => {
                self.mem.want_check.store(true, std::sync::atomic::Ordering::SeqCst);
                "The check will run in the background when the market is closed.".to_string()
            }
            "stocks-memory-load" => {
                self.mem.want_load.store(true, std::sync::atomic::Ordering::SeqCst);
                "History loading will start in the background when the market is closed.".to_string()
            }
            "stocks-review-text" => self.core.lock().unwrap().review_text(),
            _ => format!("unknown stocks command {name}"),
        };
        self.emit_view();
        out
    }

    // ------------------------------------------------------------------ the loop

    /// Wait up to `secs` seconds in one second steps: tick the engine, publish the view every 2 seconds, wake on a reload or stop.
    async fn pause(&self, secs: u64, stop: &mut watch::Receiver<bool>) {
        for i in 0..secs {
            tokio::select! {
                _ = tokio::time::sleep(std::time::Duration::from_secs(1)) => {}
                _ = self.reload.notified() => return,
                _ = stop.changed() => return,
            }
            self.housekeeping(i % 2 == 0);
        }
    }

    fn housekeeping(&self, publish: bool) {
        let now = now_ms();
        let killed = self.db.killed_at().is_some();
        {
            let mut c = self.core.lock().unwrap();
            if killed != c.killed() {
                c.set_killed(killed);
            }
            c.tick(now);
        }
        // pattern memory: the live vote at the end of each 5 minute slot, and a copy of every closed paper trade for learning
        self.mem.live_tick(&self.core, now);
        let closed = self.core.lock().unwrap().take_closed();
        if !closed.is_empty() {
            self.mem.log_live_trades(closed);
        }
        self.flush_notes();
        if publish {
            self.emit_view();
        }
    }

    fn flush_notes(&self) {
        let notes = self.core.lock().unwrap().take_notes();
        for n in notes {
            self.hub.emit(EngineEvent::Activity { ts: now_ms(), agent: AgentId::Executor, text: format!("Stocks (paper): {n}"), mint: None, source_url: None });
        }
    }

    pub async fn run(self: Arc<Self>, mut stop: watch::Receiver<bool>) {
        loop {
            if *stop.borrow() {
                return;
            }
            let s = self.core.lock().unwrap().settings.clone();
            if !s.enabled {
                self.run.lock().unwrap().connected = false;
                self.say("Stocks is off. Turn it on in the Market switch.");
                self.pause(3, &mut stop).await;
                continue;
            }
            let Some((key, secret)) = self.secrets.alpaca() else {
                self.say("Add your Alpaca paper keys in Settings, Connections, Alpaca.");
                self.pause(3, &mut stop).await;
                continue;
            };
            let client = Arc::new(Client::new(self.http.clone(), &key, &secret));
            let now = now_ms();
            let today = calendar::to_et(now).date;
            let needs_prep = self.run.lock().unwrap().prepared != Some(today);
            let near = self.core.lock().unwrap().cal.wants_connection(now);
            if needs_prep && (near || self.core.lock().unwrap().symbols().is_empty()) {
                self.prepare(&client, now).await;
                self.run.lock().unwrap().prepared = Some(today);
            }
            if !near {
                let next = self.core.lock().unwrap().cal.next_open_ms(now);
                let text = match next {
                    Some(t) => format!("Market closed. Waiting for the next session, which opens in {} hours.", ((t - now) / 3_600_000).max(0)),
                    None => "Market closed.".into(),
                };
                self.run.lock().unwrap().connected = false;
                self.say(text);
                self.pause(5, &mut stop).await;
                continue;
            }
            let why = self.session(&client, &key, &secret, &mut stop).await;
            self.run.lock().unwrap().connected = false;
            self.log(format!("data connection ended: {why}"));
            self.say(format!("Data connection ended ({why}). Trying again shortly."));
            self.pause(5, &mut stop).await;
        }
    }

    // ------------------------------------------------------------------ pattern memory and Time Travel (background)

    fn tt_env(&self) -> super::memory::Env {
        let c = self.core.lock().unwrap();
        super::memory::Env { settings: c.settings.clone(), killed: self.db.killed_at().is_some(), cal: c.cal.clone(), busy: c.open_intraday() > 0 }
    }

    /// Start the replay thread and the history job. Call once, only for a live run (not a recorded replay of the crypto engine).
    pub fn start_background(self: &Arc<Self>, stop: watch::Receiver<bool>) {
        let me = self.clone();
        self.mem.start_time_travel(Arc::new(move || me.tt_env()));
        let me = self.clone();
        tokio::spawn(async move { me.memory_loop(stop).await });
    }

    /// Every minute: if the market is closed, the app is idle and Alpaca keys are saved, bring the history up to date (once a day or
    /// when asked), and re run the walk forward check when it is a week old.
    async fn memory_loop(self: Arc<Self>, mut stop: watch::Receiver<bool>) {
        let mut last_load_day: Option<calendar::Date> = None;
        loop {
            tokio::select! {
                _ = tokio::time::sleep(std::time::Duration::from_secs(60)) => {}
                _ = stop.changed() => { self.mem.stop(); return; }
            }
            let env = self.tt_env();
            let now = now_ms();
            let s = &env.settings;
            if !s.enabled || !s.memory.enabled || self.mem.store().is_none() {
                continue;
            }
            // build the in memory indexes off the data connection's loop, so the first live question never stalls it
            if self.mem.needs_warm() {
                let me = self.clone();
                let syms = s.focus.symbols.iter().map(|x| x.to_ascii_uppercase()).collect::<Vec<_>>();
                let years = s.memory.retention_years;
                let _ = std::thread::Builder::new().name("pattern-index".into()).spawn(move || {
                    super::replay::lower_priority();
                    me.mem.warm(&syms, years);
                });
            }
            // history loading is light on the processor but follows the same pauses as Time Travel (market, battery, kill switch)
            let gate = super::replay::Gate { enabled: true, stocks_on: true, killed: env.killed, on_battery: super::replay::on_battery(), pause_on_battery: s.time_travel.pause_on_battery, busy: env.busy };
            if super::replay::should_run(&gate, &env.cal, now).is_err() {
                continue;
            }
            let today = calendar::to_et(now).date;
            let want = self.mem.want_load.swap(false, std::sync::atomic::Ordering::SeqCst);
            if want || last_load_day != Some(today) {
                if let Some((key, secret)) = self.secrets.alpaca() {
                    let client = Client::new(self.http.clone(), &key, &secret);
                    let env2 = self.clone();
                    let stop2 = stop.clone();
                    let stopper = move || *stop2.borrow() || env2.db.killed_at().is_some();
                    let r = self.mem.load_history(&client, s, now, &stopper).await;
                    match r {
                        Ok(m) => {
                            last_load_day = Some(today);
                            self.log(format!("pattern memory history: {m}"));
                        }
                        Err(e) => self.log(format!("pattern memory history stopped: {}", mask(&e))),
                    }
                }
            }
            let force = self.mem.want_check.swap(false, std::sync::atomic::Ordering::SeqCst);
            if force || self.mem.needs_validation(now_ms()) {
                let me = self.clone();
                let syms = s.focus.symbols.iter().map(|x| x.to_ascii_uppercase()).collect::<Vec<_>>();
                let years = s.memory.retention_years;
                let (tx, rx) = tokio::sync::oneshot::channel();
                // its own thread, so the lower priority never sticks to a pooled worker
                let _ = std::thread::Builder::new().name("pattern-check".into()).spawn(move || {
                    super::replay::lower_priority();
                    let _ = tx.send(me.mem.validate_now(&syms, years, now_ms()));
                });
                let v = rx.await;
                if let Ok(v) = v {
                    self.log(format!("pattern vote check: {} ({})", v.status, v.reason));
                    self.db.with_conn(|c| {
                        let _ = c.execute("INSERT INTO learning_notes(ts,kind,text,source_url,mint) VALUES(?,?,?,?,?)", rusqlite::params![now_ms(), "stocks-pattern", format!("Pattern vote check: {}. {}", v.status, v.reason), "", ""]);
                    });
                }
            }
        }
    }

    // ------------------------------------------------------------------ morning preparation

    async fn prepare(&self, client: &Client, now: i64) {
        self.say("Getting ready: reading the calendar, history and the day's movers.");
        let today = calendar::to_et(now).date;
        let end = calendar::civil_from_days(calendar::days_from_civil(today.0, today.1, today.2) + 30);
        match client.calendar(today, end).await {
            Ok(cal) => self.core.lock().unwrap().set_calendar(cal),
            Err(e) => self.log(format!("calendar not read, using the built in rules ({e})")),
        }
        let (rules, focus) = {
            let c = self.core.lock().unwrap();
            (c.settings.rules, c.settings.focus.clone())
        };
        // candidates: the core list, a fixed broader list, and what the screener says (it may be refused on the free plan)
        let only_focus = focus.mode == crate::config::FocusMode::Focus;
        let mut cand: Vec<String> = focus.symbols.iter().map(|s| s.to_ascii_uppercase()).collect();
        if !only_focus {
            cand.extend(scanner::CORE.iter().chain(scanner::SCAN_LIST.iter()).map(|s| s.to_string()));
            if let Ok(m) = client.movers(20).await {
                cand.extend(m.into_iter().map(|x| x.0));
            }
            if let Ok(a) = client.most_actives(20).await {
                cand.extend(a);
            }
        }
        let mut seen = HashSet::new();
        cand.retain(|s| seen.insert(s.clone()));
        cand.truncate(120);
        let start = iso_days_ago(now, 400);
        // All exchange volume (sip, 15 minutes late) is the fair measure of how liquid a stock is. If the plan refuses it, the one
        // exchange feed is used and the dollar volume rule is divided by 30, because that feed shows only a few percent of the volume.
        let mut rules = rules;
        let mut iex_daily = false;
        let daily = match client.bars_feed(&cand, "1Day", &start, Some(&iso_ms(now - 20 * 60_000)), 6, "sip").await {
            Ok(d) if !d.is_empty() => d,
            _ => match client.bars(&cand, "1Day", &start, None, 6).await {
                Ok(d) => {
                    iex_daily = true;
                    rules.min_dollar_volume /= 30.0;
                    d
                }
                Err(e) => {
                    self.log(format!("daily history not read ({e})"));
                    BTreeMap::new()
                }
            },
        };
        let volume_note = if iex_daily { " Daily volume came from the one exchange feed, so the dollar volume rule was loosened 30 times." } else { "" };
        let snaps = client.snapshots(&cand).await.unwrap_or_default();
        let mut cs = vec![];
        for s in &cand {
            let Some(d) = daily.get(s) else { continue };
            let bars: Vec<&Bar> = d.iter().filter(|b| calendar::to_et(b.t + 12 * 3_600_000).date < today).collect();
            if bars.len() < 15 {
                continue;
            }
            let last20 = &bars[bars.len() - 15..];
            let prev_close = bars.last().map(|b| b.c).unwrap_or(0.0);
            let sn = snaps.get(s);
            let avg_vol = last20.iter().map(|b| b.v).sum::<f64>() / last20.len() as f64;
            let frac = (calendar::to_et(now).minute.saturating_sub(570) as f64 / 390.0).clamp(0.0, 1.0);
            let price = sn.map(|x| x.last).filter(|p| *p > 0.0).unwrap_or(prev_close);
            let owned: Vec<Bar> = bars.iter().map(|b| **b).collect();
            cs.push(Candidate {
                symbol: s.clone(),
                price,
                // the free feed counts one exchange only, so a dollar volume made from it is too small: the filter is applied to the broker's own figure
                avg_dollar_volume: last20.iter().map(|b| b.v * b.c).sum::<f64>() / last20.len() as f64,
                spread_pct: sn.and_then(|x| x.quote).filter(|q| q.ok()).map(|q| q.spread_bps() / 100.0).unwrap_or(f64::NAN),
                rvol: sn.and_then(|x| x.daily).map(|d| d.v / (avg_vol * frac)).filter(|r| iex_daily && frac >= 0.05 && r.is_finite()).unwrap_or(f64::NAN), // not known before the open
                atr_pct: ind::atr(&owned, 14).map(|a| a / price * 100.0).unwrap_or(0.0),
                gap_pct: ind::gap_pct(prev_close, price).unwrap_or(0.0),
            });
        }
        // focus mode looks for no gappers: only the focus symbols are traded
        let gappers = if only_focus { vec![] } else { scanner::pick_gappers(&cs, &rules) };
        let names: Vec<String> = gappers.iter().map(|g| g.symbol.clone()).collect();
        let universe = scanner::build_universe_focus(&focus, &gappers, scanner::STREAM_CAP);
        self.log(format!("universe {} symbols, gappers: {}.{volume_note}", universe.len(), if names.is_empty() { "none".into() } else { names.join(",") }));
        {
            let mut c = self.core.lock().unwrap();
            c.set_universe(&universe, &names);
            for s in &universe {
                if let Some(d) = daily.get(s) {
                    c.load_daily(s, d.clone());
                }
            }
        }
        self.load_profiles(client, &universe, now).await;
        self.backfill_today(client, &universe, now).await;
    }

    async fn load_profiles(&self, client: &Client, universe: &[String], now: i64) {
        let start = iso_days_ago(now, 16);
        let Ok(b5) = client.bars(universe, "5Min", &start, None, 8).await else { return };
        let today = calendar::to_et(now).date;
        let mut c = self.core.lock().unwrap();
        for (sym, bars) in b5 {
            let mut days: BTreeMap<Date, Vec<f64>> = BTreeMap::new();
            for b in bars {
                let et = calendar::to_et(b.t);
                if et.date >= today || et.minute < 570 || et.minute >= 960 {
                    continue;
                }
                let slot = ((et.minute - 570) / 5) as usize;
                let d = days.entry(et.date).or_insert_with(|| vec![0.0; 78]);
                d[slot] += b.v;
            }
            let list: Vec<Vec<f64>> = days.into_values().rev().take(10).collect();
            c.load_profile(&sym, ind::cumulative_profile(&list, 78));
        }
    }

    async fn backfill_today(&self, client: &Client, universe: &[String], now: i64) {
        let et = calendar::to_et(now);
        if et.minute < 4 * 60 {
            return;
        }
        let start = calendar::utc_ms_for(et.date, 4 * 60);
        let Ok(b1) = client.bars(universe, "1Min", &iso_ms(start), None, 6).await else { return };
        let mut c = self.core.lock().unwrap();
        for (sym, bars) in b1 {
            c.backfill(&sym, &bars, now);
        }
    }

    // ------------------------------------------------------------------ the data connection

    async fn session(self: &Arc<Self>, client: &Arc<Client>, key: &str, secret: &str, stop: &mut watch::Receiver<bool>) -> String {
        self.say("Connecting to the data stream.");
        let mut ws = match connect_wss(alpaca::STREAM_IEX).await {
            Ok(w) => w,
            Err(e) => return format!("could not connect: {}", mask(&e)),
        };
        let pollers = self.start_pollers(client.clone());
        let mut subscribed: Vec<String> = vec![];
        let mut authed = false;
        let mut tick = tokio::time::interval(std::time::Duration::from_secs(1));
        let mut n = 0u64;
        let why = loop {
            tokio::select! {
                _ = stop.changed() => break "app stopping".to_string(),
                _ = self.reload.notified() => break "settings changed".to_string(),
                _ = tick.tick() => {
                    n += 1;
                    let now = now_ms();
                    if !self.core.lock().unwrap().cal.wants_connection(now) { break "the session is over".to_string(); }
                    self.housekeeping(n % 2 == 0);
                    self.maybe_rescan(client.clone(), now);
                    if authed {
                        let want = self.core.lock().unwrap().symbols();
                        if want != subscribed {
                            let add: Vec<String> = want.iter().filter(|s| !subscribed.contains(s)).cloned().collect();
                            let del: Vec<String> = subscribed.iter().filter(|s| !want.contains(s)).cloned().collect();
                            if !del.is_empty() && ws.send(Message::Text(alpaca::unsubscribe_frame(&del))).await.is_err() { break "send failed".into(); }
                            if !add.is_empty() && ws.send(Message::Text(alpaca::subscribe_frame(&add))).await.is_err() { break "send failed".into(); }
                            subscribed = want;
                        }
                    }
                    if n % 20 == 0 && ws.send(Message::Ping(vec![])).await.is_err() { break "ping failed".into(); }
                }
                m = ws.next() => {
                    match m {
                        Some(Ok(Message::Text(t))) => {
                            for msg in alpaca::parse_ws(&t) {
                                match msg {
                                    WsMsg::Connected => {
                                        // the frame holds the secret: it is sent, never logged
                                        if ws.send(Message::Text(alpaca::auth_frame(key, secret))).await.is_err() { return "send failed".into(); }
                                    }
                                    WsMsg::Authenticated => {
                                        authed = true;
                                        self.run.lock().unwrap().connected = true;
                                        self.say("Connected to the Alpaca data stream (free IEX feed).");
                                    }
                                    WsMsg::Error { code, msg } => {
                                        let text = alpaca::ws_error_text(code, &msg);
                                        self.say(text.clone());
                                        return text;
                                    }
                                    WsMsg::Quote { sym, q } => {
                                        let now = now_ms();
                                        // the feed's own time is used when it is close to ours, else the arrival time (clocks differ)
                                        let q = Quote { ts: if (now - q.ts).abs() < 20_000 { q.ts } else { now }, ..q };
                                        self.core.lock().unwrap().on_quote(&sym, q, now);
                                    }
                                    WsMsg::Bar { sym, bar } => {
                                        let now = now_ms();
                                        self.core.lock().unwrap().on_bar(&sym, bar, now);
                                    }
                                    _ => {}
                                }
                            }
                            self.flush_notes();
                        }
                        Some(Ok(Message::Close(_))) | None => break "closed by the server".to_string(),
                        Some(Err(e)) => break format!("stream error: {}", mask(&e.to_string())),
                        _ => {}
                    }
                }
            }
        };
        for p in pollers {
            p.abort();
        }
        why
    }

    /// At 9:45 look again with real volume (when the feed allows it). Runs beside the stream so the socket keeps being read.
    fn maybe_rescan(self: &Arc<Self>, client: Arc<Client>, now: i64) {
        let et = calendar::to_et(now);
        if et.minute < 585 || et.minute > 600 || self.run.lock().unwrap().rescanned == Some(et.date) {
            return;
        }
        self.run.lock().unwrap().rescanned = Some(et.date);
        let me = self.clone();
        tokio::spawn(async move { me.prepare(&client, now_ms()).await });
    }

    // ------------------------------------------------------------------ news

    fn feed_news(&self, items: Vec<(NewsItem, news::Scored)>, max_age_min: i64) {
        let now = now_ms();
        let mut c = self.core.lock().unwrap();
        for (i, sc) in items {
            if i.ts > 0 && now - i.ts > max_age_min * 60_000 {
                continue;
            }
            c.on_news(&i, sc, now);
        }
    }

    fn start_pollers(self: &Arc<Self>, client: Arc<Client>) -> Vec<tokio::task::JoinHandle<()>> {
        let s = self.core.lock().unwrap().settings.clone();
        let mut v = vec![];
        if s.news_enabled {
            let me = self.clone();
            let c = client.clone();
            v.push(tokio::spawn(async move {
                loop {
                    let mut syms = me.core.lock().unwrap().symbols();
                    {
                        // after the close and before the open the earnings lane also needs headlines about the mega cap companies
                        let core = me.core.lock().unwrap();
                        if super::extended::active_now(&core.cal, &core.settings.extended_hours, now_ms()) {
                            syms.extend(super::ledger::MEGA_CAPS.iter().map(|s| s.to_string()));
                        }
                    }
                    match c.news(&syms, 40).await {
                        Ok(items) => me.feed_news(items.into_iter().map(|i| { let sc = news::score_text(&i.headline, &i.summary); (i, sc) }).collect(), 90),
                        Err(e) => me.log(format!("news not read ({e})")),
                    }
                    tokio::time::sleep(std::time::Duration::from_secs(60)).await;
                }
            }));
        }
        if s.edgar_enabled {
            if let Some(email) = self.db.kv_get(super::EMAIL_KEY) {
                let me = self.clone();
                v.push(tokio::spawn(async move { me.edgar_loop(email).await }));
            }
        }
        if s.finnhub_enabled {
            if let Some(k) = self.secrets.get(super::secrets::FINNHUB_KEY) {
                let me = self.clone();
                v.push(tokio::spawn(async move { me.finnhub_loop(k).await }));
            }
        }
        if s.news_stream {
            let me = self.clone();
            if let Some((k, sec)) = self.secrets.alpaca() {
                v.push(tokio::spawn(async move { me.news_stream(k, sec).await }));
            }
        }
        v
    }

    async fn edgar_loop(self: Arc<Self>, email: String) {
        let ed = Edgar::new(self.http.clone(), &email);
        if self.run.lock().unwrap().cik.is_empty() {
            match ed.tickers().await {
                Ok(m) => self.run.lock().unwrap().cik = m,
                Err(e) => {
                    self.log(format!("SEC ticker list not read ({e})"));
                    return;
                }
            }
        }
        loop {
            let syms: Vec<String> = self.core.lock().unwrap().symbols().into_iter().filter(|s| !super::ledger::CORE_ETFS.contains(&s.as_str()) && !super::ledger::OTHER_ETFS.contains(&s.as_str())).collect();
            for sym in syms {
                let cik = self.run.lock().unwrap().cik.get(&sym).cloned();
                let Some(cik) = cik else { continue };
                match ed.recent_8k(&cik).await {
                    Ok(f) => {
                        let mut out = vec![];
                        for fl in f.into_iter().take(3) {
                            if !self.run.lock().unwrap().seen_filings.insert(fl.accession.clone()) {
                                continue;
                            }
                            let (score, flags, label) = edgar::item_score(&fl.items);
                            // a filing has a date, not a time: one first seen today counts as just now, an older one is stamped at noon of its day
                            let ts = match calendar::parse_date(&fl.date) { Some(d) if d == calendar::to_et(now_ms()).date => now_ms(), Some(d) => calendar::utc_ms_for(d, 12 * 60), None => 0 };
                            let item = NewsItem { id: format!("sec:{}", fl.accession), source: "SEC 8-K".into(), headline: format!("{sym} filed an 8-K{}", if label.is_empty() { String::new() } else { format!(": {label}") }), summary: String::new(), url: fl.url, symbols: vec![sym.clone()], ts };
                            out.push((item, news::Scored { score, class: label, matched: fl.items.clone(), risk_flags: flags }));
                        }
                        // filings carry a date, not a time: only the last two days count as news
                        self.feed_news(out, 2 * 24 * 60);
                    }
                    Err(e) => self.log(format!("SEC filings not read ({e})")),
                }
                tokio::time::sleep(std::time::Duration::from_millis(edgar::MIN_GAP_MS)).await;
                if self.run.lock().unwrap().seen_filings.len() > 2000 {
                    self.run.lock().unwrap().seen_filings.clear();
                }
            }
            tokio::time::sleep(std::time::Duration::from_secs(300)).await;
        }
    }

    async fn finnhub_loop(self: Arc<Self>, key: String) {
        let f = Finnhub::new(self.http.clone(), &key);
        loop {
            let syms: Vec<String> = {
                let c = self.core.lock().unwrap();
                c.symbols().into_iter().take(8).collect()
            };
            let today = calendar::date_string(calendar::to_et(now_ms()).date);
            for s in syms {
                match f.company_news(&s, &today, &today).await {
                    Ok(items) => self.feed_news(items.into_iter().take(10).map(|i| { let sc = news::score_text(&i.headline, &i.summary); (i, sc) }).collect(), 90),
                    Err(e) => {
                        self.log(format!("Finnhub news not read ({e})"));
                        break;
                    }
                }
                tokio::time::sleep(std::time::Duration::from_millis(super::finnhub::MIN_GAP_MS)).await;
            }
            tokio::time::sleep(std::time::Duration::from_secs(300)).await;
        }
    }

    /// The optional news stream. The free plan may allow one stream connection only: if the server refuses, this stops and the minute poll carries on.
    async fn news_stream(self: Arc<Self>, key: String, secret: String) {
        let Ok(mut ws) = connect_wss(alpaca::STREAM_NEWS).await else { return };
        while let Some(m) = ws.next().await {
            let Ok(Message::Text(t)) = m else { continue };
            for msg in alpaca::parse_ws(&t) {
                match msg {
                    WsMsg::Connected => {
                        let _ = ws.send(Message::Text(alpaca::auth_frame(&key, &secret))).await;
                    }
                    WsMsg::Authenticated => {
                        let _ = ws.send(Message::Text(alpaca::news_subscribe_frame())).await;
                    }
                    WsMsg::News(i) => {
                        let sc = news::score_text(&i.headline, &i.summary);
                        self.feed_news(vec![(i, sc)], 90);
                    }
                    WsMsg::Error { code, msg } => {
                        self.log(format!("news stream stopped: {}", alpaca::ws_error_text(code, &msg)));
                        return;
                    }
                    _ => {}
                }
            }
        }
    }
}

fn iso_ms(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms).map(|d| d.format("%Y-%m-%dT%H:%M:%SZ").to_string()).unwrap_or_default()
}

fn iso_days_ago(now: i64, days: i64) -> String {
    iso_ms(now - days * 86_400_000)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stocks::http::Fake;

    fn engine() -> Arc<StocksEngine> {
        let db = Arc::new(Db::open(":memory:").unwrap());
        StocksEngine::new(db, Hub::new(), Arc::new(StockSecrets::in_memory()), Arc::new(Fake::new(vec![])))
    }

    #[test]
    fn the_market_switch_saves_and_real_money_is_always_refused() {
        let e = engine();
        assert!(!e.core.lock().unwrap().settings.enabled);
        assert_eq!(e.command("stocks-market:on"), "Stocks are now on");
        assert!(Settings::load(&e.db).enabled);
        assert!(e.command("stocks-money:real").starts_with("Locked until 100 stock paper trades"));
        // even with 100 trades marked as reviewed it stays locked in this version
        e.db.kv_set(settings::REVIEWED_KEY, "100");
        assert!(e.command("stocks-money:real").contains("not built"));
        assert!(e.command("stocks-money:paper").contains("paper"));
        assert_eq!(e.command("stocks-market:maybe"), "use on or off");
        assert!(e.command("stocks-bogus").contains("unknown"));
        assert!(e.command("stocks-account:cash").contains("cash account"));
        assert_eq!(e.core.lock().unwrap().account_kind(), super::super::ledger::AccountKind::Cash);
        assert_eq!(e.command("stocks-account:wild"), "use cash or margin");
    }

    #[test]
    fn lanes_and_settings_are_validated() {
        let e = engine();
        assert_eq!(e.command("stocks-lane:orb5:off"), "orb5 is now off");
        assert!(!Settings::load(&e.db).lane_on("orb5"));
        assert!(e.command("stocks-lane:zzz:on").contains("unknown"));
        assert_eq!(e.command("stocks-config:{\"sizePct\":5,\"slip\":{\"otherBps\":20}}"), "saved");
        let s = Settings::load(&e.db);
        assert_eq!((s.size_pct, s.slip.other_bps, s.slip.core_etf_bps), (5.0, 20.0, 2.0), "a partial change keeps the other values");
        assert!(e.command("stocks-config:{\"sizePct\":90}").contains("between"));
        assert_eq!(Settings::load(&e.db).size_pct, 5.0);
        assert!(e.command("stocks-config:{not json").contains("could not be read"));
        // the starting money cannot be changed by a config patch
        e.command("stocks-config:{\"startCash\":999999}");
        assert_eq!(Settings::load(&e.db).start_cash, 10_000.0);
    }

    #[test]
    fn review_reset_and_the_view_command() {
        let e = engine();
        assert!(e.command("stocks-reviewed").starts_with("Marked 0"));
        let v: serde_json::Value = serde_json::from_str(&e.command("stocks-view")).unwrap();
        assert_eq!(v["money"], "paper");
        assert_eq!(v["enabled"], false);
        assert!(e.command("stocks-reset:5").contains("number between"));
        assert!(e.command("stocks-reset:2500").contains("$2500"));
        assert_eq!(e.core.lock().unwrap().equity(), 2500.0);
        // the view went out as an event
        assert!(e.hub.snapshot().iter().any(|ev| matches!(ev, EngineEvent::Stocks(_))));
    }

    #[test]
    fn the_kill_switch_state_is_followed() {
        let e = engine();
        e.db.kv_set("killed", "123");
        e.housekeeping(false);
        assert!(e.core.lock().unwrap().killed());
        e.db.kv_del("killed");
        e.housekeeping(false);
        assert!(!e.core.lock().unwrap().killed());
    }

    #[test]
    fn dates_for_requests() {
        assert_eq!(iso_ms(0), "1970-01-01T00:00:00Z");
        assert_eq!(iso_days_ago(86_400_000 * 3, 2), "1970-01-02T00:00:00Z");
    }
}
