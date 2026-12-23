//! Strategy Lab (SPEC 6d): replays the user's recorded feed files through EVERY lane at several entry delays, with fees and failure
//! rates, in the background, and ranks the lanes. Also the live paper leaderboard of all lanes side by side.
//!
//! Honest limits, shown with every result: the replay cannot run the checks that need the network (RugCheck, X, the funder chain,
//! holders, metadata), so the real bot would take fewer of these trades. A replay result is an UPPER BOUND.

use crate::backtest::{self, BtOpts, BtReport};
use crate::config::Config;
use crate::db::Db;
use crate::events::EngineEvent;
use crate::hub::Hub;
use crate::leaderboard::{self, Board, Point};
use crate::picker;
use crate::pump::Trade;
use crate::recorder::Recording;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

/// Printed under every Lab result and written to every Lessons note.
pub const LIMITS: &str = "Backtests skip the checks that need the network (RugCheck, X, the funder chain, holders, metadata), so the real bot would take fewer of these trades. Treat every number here as an upper bound.";

/// Plain name of a lane for the screen and the notes.
pub fn lane_label(style: &str) -> String {
    match style {
        "momentum" => "Momentum (baseline)".into(),
        "dip-40pct" => "Dip variant".into(),
        "deep-sprint" => "Deep sprint".into(),
        "explorer" => "Learning explorer (paper, not in the profit and loss)".into(),
        "grad-confirm" => "Graduation confirm".into(),
        "early-crowd" => "Early crowd".into(),
        "breakout" => "Breakout".into(),
        "second-wave" => "Second wave".into(),
        "sweep-reclaim" => "Sweep and reclaim".into(),
        "bos-fvg" => "Break and gap".into(),
        "proof-momentum" => "Momentum after proof".into(),
        "dip-reclaim" => "Dip reclaim".into(),
        "attention-early" => "Attention early".into(),
        "attention-early-clean" => "Attention early, clean".into(),
        "quick-scalp" => "Quick scalp".into(),
        "setuh-dip" => "Community dip (Setuh)".into(),
        "monty-dip-entry" => "Pullback entry (Monty)".into(),
        "monty-dip-entry-3x" => "Pullback entry, initials at 3x".into(),
        "meta-beta" => "Meta beta".into(),
        "meta-runner-dip" => "Meta runner dip".into(),
        "x-thesis" => "X thesis (followed accounts)".into(),
        "setuh-preset-momentum" => "Momentum, Setuh preset".into(),
        "tjr-preset-momentum" => "Momentum, TJR and Insentos preset".into(),
        "random-control" => "Random entry (control)".into(),
        "shadow" => "Test lane".into(),
        other => other.into(),
    }
}

// ------------------------------------------------------------------ the Lab result

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LabLane {
    pub lane: String,
    pub name: String,
    /// The headline row: the first (fastest) delay.
    pub delay_ms: i64,
    pub board: Board,
    /// The same lane filled at the slowest delay (2.5 s by default).
    pub slow_delay_ms: i64,
    pub slow: Board,
    pub coins: u32,
    pub rejected: u32,
    pub skipped_gap: u32,
    pub skipped_other: u32,
    pub failed_buys: u32,
    /// Setups the cost rule turned away, and entries the near-graduation experiment kept out.
    #[serde(default)]
    pub cost_rejected: u32,
    #[serde(default)]
    pub near_grad_skips: u32,
    /// How far the price moved against a buyer between the signal and 1 s / 2.5 s later (positive = worse).
    pub drift_signals: u32,
    pub drift_1s_pct: f64,
    pub drift_25s_pct: f64,
    /// Newest 30% of trades, judged once with the promotion rule.
    pub holdout_ok: bool,
    pub holdout_note: String,
    /// The fast fill again with PumpPortal's cheaper Local rate (`CHEAP_PORTAL_PCT`). None when the configured rate is already as low.
    #[serde(default)]
    pub cheap: Option<Board>,
    /// This lane minus the random-entry control over the same hours. None for the control itself or with too few trades.
    #[serde(default)]
    pub vs_control: Option<leaderboard::VsControl>,
}

/// PumpPortal's fee per side for trades you sign yourself (Local), percent. The configured default is the dearer Lightning rate.
pub const CHEAP_PORTAL_PCT: f64 = 0.5;

/// Why the picker's score sits low, from the same recording (the first thing the Lab shows when the main lane never trades).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct ScoreCheck {
    pub coins: u32,
    /// Coins with no trade at all in their first 60 s.
    pub silent_coins: u32,
    pub median_trades: f64,
    pub median_wallets: f64,
    pub mean_score: f64,
    pub p90_score: f64,
    pub max_score: f64,
    pub min_score: f64,
    /// Share of coins whose score reaches the bar, in percent.
    pub reach_bar_pct: f64,
    /// Average points per score part: ratio, buyers, price change, volume slope, wallets (full marks: 25, 25, 20, 15, 15).
    pub parts: Vec<f64>,
    pub part_names: Vec<String>,
    /// The entry gates that stopped the most coins at the end of the watch, most first (plain labels).
    pub blockers: Vec<Blocker>,
    /// Coins that had 5 or more distinct buyers in their first minute (the number the picker's buyer part is built on).
    pub coins_with_5_buyers: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Blocker {
    pub label: String,
    pub count: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct LabView {
    pub running: bool,
    pub cancelled: bool,
    pub started_ms: i64,
    pub finished_ms: i64,
    pub progress_pct: f64,
    pub stage: String,
    /// "" or a plain reason the run could not start or stopped.
    pub error: String,
    pub days_asked: u32,
    pub range: String,
    pub files: u32,
    pub launches: u32,
    pub coins_with_trades: u32,
    /// Coins seen and trades decoded per recorded day (coverage).
    #[serde(default)]
    pub days: Vec<crate::recorder::DayCoverage>,
    pub gaps: u32,
    pub min_trades: u32,
    pub buy_fail_pct: f64,
    pub sell_fail_pct: f64,
    pub lanes: Vec<LabLane>,
    pub score_check: Option<ScoreCheck>,
    /// The last exit comparison (one lane, three exit sets).
    #[serde(default)]
    pub exit_compare: Option<backtest::ExitCompare>,
    /// The scam checks report card: per signal, the coins it flagged or blocked and how they did over the next 15 minutes.
    #[serde(default)]
    pub signal_card: Option<crate::signal_card::SignalCard>,
    /// The last exit-tuning sweep (one lane, 378 trailing, hard and time stop settings, Holm corrected). Advice only.
    #[serde(default)]
    pub exit_sweep: Option<crate::sweep::SweepResult>,
    pub limits: String,
}

fn bt_points(trades: &[backtest::BtTrade]) -> Vec<Point> {
    trades.iter().map(|t| Point { ts: t.exit_ms, pnl_sol: t.pnl_sol, ret: t.ret }).collect()
}

fn lane_board(trades: &[backtest::BtTrade], min_trades: u32, resamples: u32) -> Board {
    leaderboard::board(&bt_points(trades), min_trades, resamples)
}

/// Turn the headline and the slow-fill reports of one lane into a Lab row.
pub fn lab_lane(fast: &BtReport, slow: &BtReport, min_trades: u32, resamples: u32) -> LabLane {
    LabLane {
        lane: fast.lane.clone(),
        name: lane_label(&fast.lane),
        delay_ms: fast.delay_ms,
        board: lane_board(&fast.trades, min_trades, resamples),
        slow_delay_ms: slow.delay_ms,
        slow: lane_board(&slow.trades, min_trades, resamples),
        coins: fast.coins,
        rejected: fast.rejected,
        skipped_gap: fast.skipped_gap,
        skipped_other: fast.skipped_other,
        failed_buys: fast.failed_buys,
        cost_rejected: fast.cost_rejected,
        near_grad_skips: fast.near_grad_skips,
        drift_signals: fast.drift.signals,
        drift_1s_pct: fast.drift.mean_1s_pct,
        drift_25s_pct: fast.drift.mean_25s_pct,
        holdout_ok: fast.holdout_ok,
        holdout_note: fast.holdout_note.clone(),
        cheap: None,
        vs_control: None,
    }
}

// ------------------------------------------------------------------ why the scores are low

fn median(v: &mut Vec<f64>) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    v.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    v[v.len() / 2]
}

/// The score of every recorded coin at the end of the watch window, with the five parts, so a screen can show what the number is made of.
pub fn score_check(rec: &Recording, cfg: &Config) -> ScoreCheck {
    let tuned = crate::learning::Tuned::from_config(cfg);
    let at = cfg.entry.min_age_seconds as i64 * 1000;
    let none: Vec<Trade> = vec![];
    let (mut scores, mut trades_n, mut wallets_n) = (vec![], vec![], vec![]);
    let (mut silent, mut reach, mut five) = (0u32, 0u32, 0u32);
    let mut blockers: std::collections::BTreeMap<String, u32> = Default::default();
    let mut parts = [0.0f64; 5];
    let mut names: Vec<String> = vec![];
    for (t0, msg) in &rec.launches {
        let all = rec.trades.get(&msg.mint).unwrap_or(&none);
        let n = all.partition_point(|t| t.recv_ms <= t0 + at);
        let seen = &all[..n];
        if seen.is_empty() {
            silent += 1;
        }
        let lp = if msg.v_tokens_in_bonding_curve > 0.0 { msg.v_sol_in_bonding_curve / msg.v_tokens_in_bonding_curve } else { 0.0 };
        let o = picker::observe(seen, &msg.trader_public_key, msg.initial_buy, lp, (msg.v_sol_in_bonding_curve - 30.0).max(0.0), at as f64 / 1000.0, t0 + at);
        let sc = picker::score_with(&o, &tuned.cfg, &tuned.weights);
        if sc.score >= cfg.observation.min_score {
            reach += 1;
        }
        for (i, p) in sc.parts.iter().enumerate().take(5) {
            parts[i] += p.1;
            if names.len() < 5 {
                names.push(p.0.to_string());
            }
        }
        for g in &sc.gates {
            *blockers.entry(picker::gate_label(g).to_string()).or_default() += 1;
        }
        if o.unique_buyers >= 5 {
            five += 1;
        }
        scores.push(sc.score);
        trades_n.push(seen.len() as f64);
        wallets_n.push(o.wallets as f64);
    }
    let coins = scores.len() as u32;
    let mean = if coins > 0 { scores.iter().sum::<f64>() / coins as f64 } else { 0.0 };
    let mut sorted = scores.clone();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let p90 = if sorted.is_empty() { 0.0 } else { sorted[((sorted.len() - 1) as f64 * 0.9) as usize] };
    let mut blockers: Vec<Blocker> = blockers.into_iter().map(|(label, count)| Blocker { label, count }).collect();
    blockers.sort_by(|a, b| b.count.cmp(&a.count).then(a.label.cmp(&b.label)));
    blockers.truncate(5);
    ScoreCheck {
        coins,
        silent_coins: silent,
        median_trades: median(&mut trades_n),
        median_wallets: median(&mut wallets_n),
        mean_score: mean,
        p90_score: p90,
        max_score: sorted.last().copied().unwrap_or(0.0),
        min_score: sorted.first().copied().unwrap_or(0.0),
        reach_bar_pct: if coins > 0 { reach as f64 / coins as f64 * 100.0 } else { 0.0 },
        parts: parts.iter().map(|p| if coins > 0 { p / coins as f64 } else { 0.0 }).collect(),
        part_names: names,
        blockers,
        coins_with_5_buyers: five,
    }
}

// ------------------------------------------------------------------ the run

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct LabParams {
    /// Use the last N days of recordings. 0 = all.
    pub days: u32,
}

/// What the app keeps while a Lab run exists. One run at a time.
pub struct Lab {
    db: Arc<Db>,
    hub: Arc<Hub>,
    cfg: Config,
    rec_dir: Option<std::path::PathBuf>,
    state: Mutex<LabView>,
    running: AtomicBool,
    cancel: Arc<AtomicBool>,
}

fn day_before(now_ms: i64, days: u32) -> String {
    crate::timefmt::date_utc(now_ms - days as i64 * 86_400_000)
}

impl Lab {
    pub fn new(db: Arc<Db>, hub: Arc<Hub>, cfg: Config, rec_dir: Option<std::path::PathBuf>) -> Arc<Lab> {
        let last: Option<LabView> = db.kv_get("lab.last").and_then(|j| serde_json::from_str(&j).ok());
        let mut view = last.unwrap_or_default();
        // a run that was cut short by a restart is not running any more
        view.running = false;
        view.limits = LIMITS.into();
        view.min_trades = cfg.strategies.lab.min_trades;
        Arc::new(Lab { db, hub, cfg, rec_dir, state: Mutex::new(view), running: AtomicBool::new(false), cancel: Arc::new(AtomicBool::new(false)) })
    }

    pub fn view(&self) -> LabView {
        self.state.lock().unwrap().clone()
    }

    pub fn emit(&self) {
        self.hub.emit(EngineEvent::Lab(Box::new(self.view())));
    }

    pub fn cancel(&self) -> String {
        if self.running.load(Ordering::SeqCst) {
            self.cancel.store(true, Ordering::SeqCst);
            "stopping".into()
        } else {
            "no run is going".into()
        }
    }

    fn set(&self, f: impl FnOnce(&mut LabView)) {
        f(&mut self.state.lock().unwrap());
    }

    /// Start a run in the background. Returns a short answer for the UI at once.
    pub fn start(self: &Arc<Self>, params: LabParams, now_ms: i64) -> String {
        if self.running.swap(true, Ordering::SeqCst) {
            return "A Lab run is already going.".into();
        }
        self.cancel.store(false, Ordering::SeqCst);
        let lab = self.clone();
        let days = if params.days > 0 { params.days } else { self.cfg.strategies.lab.default_days };
        self.set(|v| {
            let keep = std::mem::take(&mut v.lanes);
            let keep_cmp = v.exit_compare.take();
            let keep_card = v.signal_card.take();
            let keep_sweep = v.exit_sweep.take();
            *v = LabView { signal_card: keep_card, exit_sweep: keep_sweep, running: true, started_ms: now_ms, stage: "Reading the recorded files".into(), days_asked: days, limits: LIMITS.into(), min_trades: self.cfg.strategies.lab.min_trades, buy_fail_pct: self.cfg.strategies.lab.buy_fail_pct, sell_fail_pct: self.cfg.strategies.lab.sell_fail_pct, lanes: keep, exit_compare: keep_cmp, ..Default::default() };
        });
        self.emit();
        std::thread::spawn(move || {
            let res = lab.run(days, now_ms);
            if let Err(e) = res {
                lab.set(|v| {
                    v.error = e;
                    v.stage = "Stopped".into();
                });
            }
            lab.set(|v| {
                v.running = false;
                v.finished_ms = crate::rpc::now_ms();
            });
            lab.running.store(false, Ordering::SeqCst);
            let view = lab.view();
            if let Ok(j) = serde_json::to_string(&view) {
                lab.db.kv_set("lab.last", &j);
            }
            lab.emit();
            if view.error.is_empty() && !view.cancelled {
                crate::vault::on_lab(&lab.db, crate::rpc::now_ms(), &view);
            }
        });
        "Lab run started. It runs in the background.".into()
    }

    /// Replay one lane's entries with three exit sets and show them side by side. Runs in the background like a Lab run.
    pub fn start_compare(self: &Arc<Self>, lane: String, days: u32, now_ms: i64) -> String {
        if !backtest::all_lanes(&self.cfg).iter().any(|l| *l == lane) {
            return format!("Unknown lane {lane}.");
        }
        if self.running.swap(true, Ordering::SeqCst) {
            return "A Lab run is already going.".into();
        }
        self.cancel.store(false, Ordering::SeqCst);
        let lab = self.clone();
        let days = if days > 0 { days } else { self.cfg.strategies.lab.default_days };
        self.set(|v| {
            v.running = true;
            v.cancelled = false;
            v.error = String::new();
            v.started_ms = now_ms;
            v.progress_pct = 0.0;
            v.stage = format!("Comparing exits for {}", lane_label(&lane));
        });
        self.emit();
        std::thread::spawn(move || {
            let res = lab.compare(&lane, days, now_ms);
            if let Err(e) = res {
                lab.set(|v| {
                    v.error = e;
                    v.stage = "Stopped".into();
                });
            }
            lab.set(|v| {
                v.running = false;
                v.finished_ms = crate::rpc::now_ms();
            });
            lab.running.store(false, Ordering::SeqCst);
            if let Ok(j) = serde_json::to_string(&lab.view()) {
                lab.db.kv_set("lab.last", &j);
            }
            lab.emit();
        });
        "Exit comparison started. It runs in the background.".into()
    }

    /// Sweep one lane's trailing stop, hard stop and time stop over its replayed entries (SPEC 6g). Runs in the background like a Lab run.
    /// The result is advice: a surviving setting is stored for the learning loop, never applied here.
    pub fn start_sweep(self: &Arc<Self>, lane: String, days: u32, now_ms: i64) -> String {
        if !backtest::all_lanes(&self.cfg).iter().any(|l| *l == lane) {
            return format!("Unknown lane {lane}.");
        }
        if self.running.swap(true, Ordering::SeqCst) {
            return "A Lab run is already going.".into();
        }
        self.cancel.store(false, Ordering::SeqCst);
        let lab = self.clone();
        let days = if days > 0 { days } else { self.cfg.strategies.lab.default_days };
        self.set(|v| {
            v.running = true;
            v.cancelled = false;
            v.error = String::new();
            v.started_ms = now_ms;
            v.progress_pct = 0.0;
            v.stage = format!("Sweeping exits for {}", lane_label(&lane));
        });
        self.emit();
        std::thread::spawn(move || {
            let res = lab.sweep_lane(&lane, days, now_ms);
            if let Err(e) = res {
                lab.set(|v| {
                    v.error = e;
                    v.stage = "Stopped".into();
                });
            }
            lab.set(|v| {
                v.running = false;
                v.finished_ms = crate::rpc::now_ms();
            });
            lab.running.store(false, Ordering::SeqCst);
            if let Ok(j) = serde_json::to_string(&lab.view()) {
                lab.db.kv_set("lab.last", &j);
            }
            lab.emit();
        });
        "Exit sweep started. It runs in the background.".into()
    }

    fn sweep_lane(&self, lane: &str, days: u32, now_ms: i64) -> Result<(), String> {
        let dir = self.rec_dir.clone().ok_or("The raw feed recording is off in this run, so there is nothing to replay.")?;
        let from = if days > 0 { day_before(now_ms, days) } else { String::new() };
        let rec = crate::recorder::read_dir(&dir, &from, "")?;
        if rec.files == 0 {
            return Err(format!("No recorded files in {}. Leave the app running a day or two first.", dir.display()));
        }
        let lab = &self.cfg.strategies.lab;
        let r = crate::sweep::run(&rec, lane, &self.cfg, lab.delays_ms[0], lab.buy_fail_pct, lab.sell_fail_pct, &|d, t| self.set(|v| v.progress_pct = (d as f64 / t.max(1) as f64 * 100.0).min(99.0)), &self.cancel, now_ms);
        crate::sweep::store(&self.db, &r);
        self.set(|v| {
            v.exit_sweep = Some(r);
            v.progress_pct = 100.0;
            v.stage = "Done".into();
        });
        Ok(())
    }

    fn compare(&self, lane: &str, days: u32, now_ms: i64) -> Result<(), String> {
        let dir = self.rec_dir.clone().ok_or("The raw feed recording is off in this run, so there is nothing to replay.")?;
        let from = if days > 0 { day_before(now_ms, days) } else { String::new() };
        let rec = crate::recorder::read_dir(&dir, &from, "")?;
        if rec.files == 0 {
            return Err(format!("No recorded files in {}. Leave the app running a day or two first.", dir.display()));
        }
        let lab = &self.cfg.strategies.lab;
        let mut o = BtOpts::new(lane, self.cfg.clone());
        o.delay_ms = lab.delays_ms[0];
        o.buy_fail_pct = lab.buy_fail_pct;
        o.sell_fail_pct = lab.sell_fail_pct;
        let r = backtest::compare_exits(&rec, &o, &|d, t| self.set(|v| v.progress_pct = (d as f64 / t.max(1) as f64 * 100.0).min(99.0)), &self.cancel);
        self.set(|v| {
            v.exit_compare = Some(r);
            v.progress_pct = 100.0;
            v.stage = "Done".into();
        });
        Ok(())
    }

    fn run(&self, days: u32, now_ms: i64) -> Result<(), String> {
        let dir = self.rec_dir.clone().ok_or("The raw feed recording is off in this run, so there is nothing to replay.")?;
        let from = if days > 0 { day_before(now_ms, days) } else { String::new() };
        let rec = crate::recorder::read_dir(&dir, &from, "")?;
        if rec.files == 0 {
            return Err(format!("No recorded files in {}. The app records the feed while it runs (Settings > Recording). Leave it running a day or two first.", dir.display()));
        }
        let cfg = &self.cfg;
        let lab = &cfg.strategies.lab;
        let lanes = backtest::all_lanes(cfg);
        let delays = lab.delays_ms.clone();
        let fast_delay = delays[0];
        let slow_delay = *delays.last().unwrap_or(&fast_delay);
        // headline delay and the slow one (the same run twice when only one delay is set), plus the fast one at the cheaper
        // PumpPortal rate: (delay, cheap rate)
        let mut want: Vec<(i64, bool)> = vec![(fast_delay, false)];
        if slow_delay != fast_delay {
            want.push((slow_delay, false));
        }
        if cfg.fees.pump_portal_pct_per_side > CHEAP_PORTAL_PCT {
            want.push((fast_delay, true));
        }
        let mut cheap_cfg = cfg.clone();
        cheap_cfg.fees.pump_portal_pct_per_side = CHEAP_PORTAL_PCT;
        self.set(|v| {
            v.files = rec.files as u32;
            v.launches = rec.launches.len() as u32;
            v.coins_with_trades = rec.trades.len() as u32;
            v.days = crate::recorder::coverage(&rec);
            v.gaps = rec.gaps.len() as u32;
            v.range = match (rec.launches.first(), rec.launches.last()) {
                (Some(a), Some(b)) => format!("{} to {}", crate::timefmt::date_utc(a.0), crate::timefmt::date_utc(b.0)),
                _ => "no launches".into(),
            };
            v.stage = "Checking the scores".into();
            v.score_check = Some(score_check(&rec, cfg));
        });
        self.emit();
        let jobs: Vec<(usize, i64, bool)> = lanes.iter().enumerate().flat_map(|(i, _)| want.iter().map(move |(d, c)| (i, *d, *c))).collect();
        let done: Vec<AtomicU32> = jobs.iter().map(|_| AtomicU32::new(0)).collect();
        let total_per_job = rec.launches.len().max(1) as u32;
        let results: Mutex<Vec<Option<BtReport>>> = Mutex::new(jobs.iter().map(|_| None).collect());
        let next = std::sync::atomic::AtomicUsize::new(0);
        let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2).clamp(1, 4);
        let finished = AtomicU32::new(0);
        std::thread::scope(|sc| {
            for _ in 0..threads {
                sc.spawn(|| loop {
                    let i = next.fetch_add(1, Ordering::SeqCst);
                    if i >= jobs.len() || self.cancel.load(Ordering::Relaxed) {
                        break;
                    }
                    let (li, delay, cheap) = jobs[i];
                    let mut o = BtOpts::new(&lanes[li], if cheap { cheap_cfg.clone() } else { cfg.clone() });
                    o.delay_ms = delay;
                    o.buy_fail_pct = lab.buy_fail_pct;
                    o.sell_fail_pct = lab.sell_fail_pct;
                    let r = backtest::run_with(&rec, &o, &|d, _| done[i].store(d, Ordering::Relaxed), &self.cancel);
                    results.lock().unwrap()[i] = Some(r);
                    finished.fetch_add(1, Ordering::SeqCst);
                });
            }
            // report progress about twice a second until every job is done or the run is stopped
            loop {
                let all_done = finished.load(Ordering::SeqCst) as usize >= jobs.len() || (self.cancel.load(Ordering::Relaxed) && next.load(Ordering::SeqCst) >= jobs.len());
                let sum: u64 = done.iter().map(|d| d.load(Ordering::Relaxed) as u64).sum();
                let finished_jobs = finished.load(Ordering::SeqCst) as u64;
                let pct = ((sum.max(finished_jobs * total_per_job as u64)) as f64 / (jobs.len() as u64 * total_per_job as u64) as f64 * 100.0).min(99.0);
                let stage = format!("Replaying the lanes ({} of {} runs finished)", finished_jobs, jobs.len());
                self.set(|v| {
                    v.progress_pct = pct;
                    v.stage = stage;
                });
                self.emit();
                if all_done || (finished.load(Ordering::SeqCst) as usize) >= jobs.len() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(500));
            }
        });
        if self.cancel.load(Ordering::Relaxed) {
            self.set(|v| {
                v.cancelled = true;
                v.stage = "Stopped by you".into();
            });
            return Ok(());
        }
        let res = results.into_inner().unwrap();
        let rs = cfg.learning.bootstrap_resamples;
        let mut out = vec![];
        for (li, name) in lanes.iter().enumerate() {
            let find = |d: i64, c: bool| jobs.iter().position(|j| *j == (li, d, c)).and_then(|i| res[i].as_ref());
            let (Some(fast), Some(slow)) = (find(fast_delay, false), find(slow_delay, false)) else { continue };
            let mut row = lab_lane(fast, slow, lab.min_trades, rs);
            row.cheap = find(fast_delay, true).map(|r| lane_board(&r.trades, lab.min_trades, rs));
            if !cfg.strategies.is_control(name) {
                let control = lanes.iter().position(|l| cfg.strategies.is_control(l));
                let control = control.and_then(|ci| jobs.iter().position(|j| *j == (ci, fast_delay, false))).and_then(|i| res[i].as_ref());
                row.vs_control = control.and_then(|r| leaderboard::vs_control(&bt_points(&fast.trades), &bt_points(&r.trades)));
            }
            out.push(row);
        }
        // best first: promising lanes, then by mean return per trade
        out.sort_by(|a, b| {
            let rank = |l: &LabLane| match l.board.verdict {
                leaderboard::Verdict::Promising => 0,
                leaderboard::Verdict::Unclear => 1,
                leaderboard::Verdict::Losing => 2,
                leaderboard::Verdict::NotEnough => 3,
            };
            rank(a).cmp(&rank(b)).then(b.board.mean_ret_pct.partial_cmp(&a.board.mean_ret_pct).unwrap_or(std::cmp::Ordering::Equal))
        });
        // the scam checks report card: the logged signals of the replayed days against the recorded trades of each coin
        let since = if days > 0 { now_ms - days as i64 * 86_400_000 } else { 0 };
        let card = crate::signal_card::build(&crate::signal_card::rows_since(&self.db, since), &rec.trades, now_ms);
        crate::signal_card::write_observations(&self.db, &card, now_ms);
        self.set(|v| {
            v.lanes = out;
            v.signal_card = Some(card);
            v.progress_pct = 100.0;
            v.stage = "Done".into();
        });
        Ok(())
    }
}

// ------------------------------------------------------------------ the live paper leaderboard

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LaneLive {
    pub lane: String,
    pub name: String,
    pub on: bool,
    /// The note of an auto-pause (new entries are off), empty when running.
    pub paused: String,
    pub open: u32,
    pub board: Board,
    pub drift_signals: u32,
    pub drift_1s_pct: f64,
    pub drift_25s_pct: f64,
    /// True for the lanes the Lab can switch (everything except the learning test lane).
    pub switchable: bool,
    /// The structure filter, the re-check and the trader preset this lane runs with (SPEC 6e). None for lanes that have no such options.
    #[serde(default)]
    pub opts: Option<crate::config::ResolvedOpts>,
    /// This lane minus the random-entry control over the same hours.
    #[serde(default)]
    pub vs_control: Option<leaderboard::VsControl>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct LanesView {
    pub ts: i64,
    pub min_trades: u32,
    pub lanes: Vec<LaneLive>,
    /// The Strategy allocator: the best strategy right now and the weight of every lane.
    #[serde(default)]
    pub allocator: crate::allocator::AllocView,
    /// Lanes and exit variants compared side by side (the control not counted), and what that means.
    #[serde(default)]
    pub variants_tried: u32,
    #[serde(default)]
    pub variants_note: String,
}

/// The more things are compared, the more likely one of them looks good by luck.
pub fn variants_note(lanes: u32, exits: u32) -> String {
    format!("{} variants tried ({lanes} lanes and {exits} other exits on the same trades). With this many, some will look good by luck, so judge a lane by how it does against the random control and by trades made after you picked it.", lanes + exits)
}

/// Live paper results of every lane, side by side, from the closed paper trades in SQLite.
pub fn lanes_view(trader: &crate::trader::Trader, now_ms: i64) -> LanesView {
    let cfg = &trader.cfg;
    let min = cfg.strategies.lab.min_trades;
    let rs = cfg.learning.bootstrap_resamples;
    let mut lanes = vec![];
    let points = |style: &str| -> Vec<Point> { trader.db.load_closed(style, false).into_iter().filter(|p| p.size_sol > 0.0).map(|p| Point { ts: p.exit_ms.unwrap_or(p.entry_ms), pnl_sol: p.pnl_sol, ret: p.pnl_sol / p.size_sol }).collect() };
    let control = points(&cfg.strategies.random_control.style);
    for l in &trader.lanes {
        // the learning lane has its own card (hundreds of trades: a leaderboard with a bootstrap over all of them every 10 s would cost CPU)
        let is_control = cfg.strategies.is_control(&l.style);
        if l.style == crate::learning::SHADOW_LANE || (trader.is_learning_lane(&l.style) && !is_control) {
            continue;
        }
        let pts = points(&l.style);
        let (n, d1, d25) = trader.db.fill_drift_summary(&l.style);
        lanes.push(LaneLive {
            lane: l.style.clone(),
            name: lane_label(&l.style),
            on: trader.lane_enabled(&l.style),
            paused: trader.lane_pause_note(&l.style).unwrap_or_default(),
            open: trader.lane_open(&l.style) as u32,
            board: leaderboard::board(&pts, min, rs),
            drift_signals: n,
            drift_1s_pct: d1,
            drift_25s_pct: d25,
            switchable: true,
            opts: if !is_control && cfg.strategies.styles().iter().any(|s| *s == l.style) { Some(trader.lane_opts(&l.style)) } else { None },
            vs_control: if is_control { None } else { leaderboard::vs_control(&pts, &control) },
        });
    }
    let allocator = trader.alloc_view(&lanes);
    let compared = lanes.iter().filter(|l| !cfg.strategies.is_control(&l.lane) && !crate::learning::is_shadow(&l.lane)).count() as u32;
    // the real exit of a trade is the lane itself, so it is not counted again
    let exits = crate::twins::Variant::all(cfg.learning.lab_extra_exit_sets).len().saturating_sub(1) as u32;
    LanesView { ts: now_ms, min_trades: min, lanes, allocator, variants_tried: compared + exits, variants_note: variants_note(compared, exits) }
}

// ------------------------------------------------------------------ text for Obsidian

pub fn lessons_text(v: &LabView) -> String {
    let mut s = format!("Strategy Lab run on recorded data, {} ({} launches, {} files, {} feed gap(s)). Entry delays {} and {} ms, buy fail rate {}%, sell fail rate {}%.\n\n", if v.range.is_empty() { "no range".to_string() } else { v.range.clone() }, v.launches, v.files, v.gaps, v.lanes.first().map(|l| l.delay_ms).unwrap_or(0), v.lanes.first().map(|l| l.slow_delay_ms).unwrap_or(0), v.buy_fail_pct, v.sell_fail_pct);
    s.push_str("| Lane | Trades | Win rate | Net SOL | Avg per trade | Profit factor | Max drawdown | 95% range of the mean | Verdict | At the slow fill |\n|---|---|---|---|---|---|---|---|---|---|\n");
    for l in &v.lanes {
        let b = &l.board;
        let ci = match (b.ci_low_pct, b.ci_high_pct) {
            (Some(a), Some(c)) => format!("{a:+.2}% to {c:+.2}%"),
            _ => "n/a".into(),
        };
        s.push_str(&format!("| {} | {} | {:.1}% | {:+.4} | {:+.5} | {} | {:.4} | {ci} | {} | {:+.2}% per trade, {} |\n", l.name, b.trades, b.win_rate_pct, b.net_pnl_sol, b.avg_pnl_sol, b.profit_factor.map(|p| format!("{p:.2}")).unwrap_or_else(|| "n/a".into()), b.max_drawdown_sol, b.verdict_text, l.slow.mean_ret_pct, l.slow.verdict_text));
    }
    if v.lanes.iter().any(|l| l.cheap.is_some()) {
        s.push_str(&format!("\nThe table uses PumpPortal's Lightning rate. At the Local rate of {CHEAP_PORTAL_PCT}% per side (only if you sign trades yourself):\n"));
        for l in &v.lanes {
            if let Some(c) = l.cheap.as_ref().filter(|c| c.trades > 0) {
                s.push_str(&format!("- {}: {:+.2}% per trade over {} trades, {}\n", l.name, c.mean_ret_pct, c.trades, c.verdict_text));
            }
        }
    }
    if v.lanes.iter().any(|l| l.vs_control.is_some()) {
        s.push_str("\nAgainst the random-entry control over the same hours (percentage points per trade):\n");
        for l in &v.lanes {
            if let Some(c) = l.vs_control {
                s.push_str(&format!("- {}: {:+.2} ({} lane and {} control trades)\n", l.name, c.diff_pct, c.lane_trades, c.control_trades));
            }
        }
    }
    s.push_str(&format!("\n{}\n", v.limits));
    if let Some(c) = &v.signal_card {
        s.push('\n');
        s.push_str(&crate::signal_card::card_text(c));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pump::FeedMsg;

    fn cfg() -> Config {
        Config::from_json(include_str!("../../config.json")).unwrap()
    }

    fn rec_with_coins(n: usize, trades_each: usize) -> Recording {
        let mut rec = Recording::default();
        for i in 0..n {
            let t0 = 1_800_000_000_000 + i as i64 * 10_000;
            let mint = format!("M{i}");
            rec.launches.push((t0, FeedMsg { mint: mint.clone(), symbol: format!("S{i}"), trader_public_key: "Dev".into(), bonding_curve_key: format!("C{i}"), v_sol_in_bonding_curve: 30.0, v_tokens_in_bonding_curve: 1.073e9, tx_type: "create".into(), ..Default::default() }));
            let v: Vec<Trade> = (0..trades_each)
                .map(|k| {
                    let v_sol = 30.0 + (k + 1) as f64 * 0.5;
                    Trade { mint: mint.clone(), user: format!("u{k}"), is_buy: true, sol: 0.5, tokens: 1.0e6, slot: 1000 + k as u64 * 3, signature: format!("{mint}{k}"), recv_ms: t0 + 5_000 + k as i64 * 4_000, v_sol, v_tokens: 30.0 * 1.073e9 / v_sol, real_sol: (k + 1) as f64 * 0.5, ..Default::default() }
                })
                .collect();
            rec.trades.insert(mint, v);
        }
        rec.finish();
        rec
    }

    #[test]
    fn the_score_check_shows_what_a_quiet_recording_scores_and_what_80_needs() {
        // 6 coins with 2 trades each in their first minute, 2 with none
        let mut rec = rec_with_coins(6, 2);
        rec.launches.push((1_800_001_000_000, FeedMsg { mint: "dead".into(), trader_public_key: "Dev".into(), v_sol_in_bonding_curve: 30.0, v_tokens_in_bonding_curve: 1.073e9, ..Default::default() }));
        let s = score_check(&rec, &cfg());
        assert_eq!((s.coins, s.silent_coins), (7, 1));
        assert!(s.mean_score < 80.0 && s.reach_bar_pct == 0.0, "{s:?}");
        assert_eq!(s.parts.len(), 5);
        assert_eq!(s.part_names.first().map(|x| x.as_str()), Some("buy/sell ratio"));
        // quiet coins fail the entry gates, and the biggest blocker is named in plain words
        assert!(!s.blockers.is_empty() && s.blockers[0].count >= 1, "{:?}", s.blockers);
        assert_eq!(s.coins_with_5_buyers, 0);
        // a busy recording does reach the bar
        let busy = score_check(&rec_with_coins(3, 14), &cfg());
        assert!(busy.reach_bar_pct > 0.0, "{busy:?}");
    }

    #[test]
    fn a_lab_row_carries_the_fast_row_the_slow_row_and_the_drift() {
        let mk = |delay: i64, ret: f64| BtReport {
            lane: "breakout".into(),
            coins: 100,
            skipped_gap: 1,
            skipped_other: 2,
            rejected: 90,
            failed_buys: 1,
            cost_rejected: 0,
            near_grad_skips: 0,
            drift: backtest::DriftStat { signals: 7, mean_1s_pct: 0.8, mean_25s_pct: 2.1 },
            trades: (0..40).map(|i| backtest::BtTrade { mint: format!("m{i}"), symbol: "S".into(), entry_ms: i, exit_ms: i + 10, size_sol: 0.1, pnl_sol: ret * 0.1, ret: ret + if i % 2 == 0 { 0.01 } else { -0.01 }, reason: "x".into(), hold_secs: 5.0, signal_ms: i, peak_pct: 0.0, reverted_sells: 0 }).collect(),
            all: Default::default(),
            train: Default::default(),
            holdout: Default::default(),
            holdout_ok: false,
            holdout_note: "n".into(),
            delay_ms: delay,
            size_sol: 0.1,
            range: "r".into(),
        };
        let row = lab_lane(&mk(1000, 0.05), &mk(2500, -0.05), 30, 2000);
        assert_eq!((row.lane.as_str(), row.name.as_str()), ("breakout", "Breakout"));
        assert_eq!((row.delay_ms, row.slow_delay_ms), (1000, 2500));
        assert_eq!(row.board.verdict, leaderboard::Verdict::Promising);
        assert_eq!(row.slow.verdict, leaderboard::Verdict::Losing);
        assert_eq!((row.drift_signals, row.failed_buys), (7, 1));
        assert!((row.drift_25s_pct - 2.1).abs() < 1e-9);
        assert_eq!(row.cheap, None, "filled in only by a run that replays the cheaper rate");
    }

    #[tokio::test]
    async fn a_lab_run_in_the_background_replays_every_lane_reports_progress_and_saves_the_result() {
        let dir = std::env::temp_dir().join(format!("ct-lab-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let rec = crate::recorder::Recorder::new(dir.clone(), crate::config::RecorderCfg::default());
        let sc = crate::replay::scenario("hot").unwrap();
        let t0 = 1_795_000_000_000;
        rec.record_launch(t0, &sc.create);
        for (o, t) in &sc.events {
            rec.record_trade(&Trade { recv_ms: t0 + o, ..t.clone() });
        }
        rec.flush();
        let db = Arc::new(Db::open(":memory:").unwrap());
        let hub = Hub::new();
        let mut events = hub.subscribe();
        let lab = Lab::new(db.clone(), hub.clone(), cfg(), Some(dir.clone()));
        assert!(lab.start(LabParams::default(), crate::rpc::now_ms()).contains("started"));
        assert!(lab.start(LabParams::default(), crate::rpc::now_ms()).contains("already"), "one run at a time");
        let mut saw_running = false;
        let mut last = None;
        for _ in 0..400 {
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            while let Ok(e) = events.try_recv() {
                if let EngineEvent::Lab(v) = e {
                    saw_running |= v.running;
                    last = Some(v);
                }
            }
            if last.as_ref().map(|v| !v.running && v.stage == "Done").unwrap_or(false) {
                break;
            }
        }
        let v = last.expect("the Lab sent events");
        assert!(saw_running && v.error.is_empty(), "{v:?}");
        assert_eq!(v.stage, "Done");
        assert_eq!(v.lanes.len(), 23, "every lane is replayed: {:?}", v.lanes.iter().map(|l| &l.lane).collect::<Vec<_>>());
        for l in &v.lanes {
            assert_eq!((l.delay_ms, l.slow_delay_ms), (1000, 2500), "{}", l.lane);
        }
        assert!(v.score_check.is_some() && v.limits.contains("upper bound"));
        assert_eq!(v.launches, 1);
        // the result is saved and survives a restart
        let again = Lab::new(db, hub, cfg(), Some(dir.clone()));
        assert_eq!(again.view().lanes.len(), 23);
        for l in ["sweep-reclaim", "bos-fvg", "proof-momentum", "dip-reclaim", "attention-early", "attention-early-clean", "quick-scalp"] {
            assert!(v.lanes.iter().any(|x| x.lane == l), "{l} is in the Lab leaderboard");
        }
        assert!(!again.view().running);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn an_exit_comparison_runs_in_the_background_and_keeps_the_leaderboard() {
        let dir = std::env::temp_dir().join(format!("ct-lab-cmp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let rec = crate::recorder::Recorder::new(dir.clone(), crate::config::RecorderCfg::default());
        let sc = crate::replay::scenario("hot").unwrap();
        let t0 = 1_795_000_000_000;
        rec.record_launch(t0, &sc.create);
        for (o, t) in &sc.events {
            rec.record_trade(&Trade { recv_ms: t0 + o, ..t.clone() });
        }
        rec.flush();
        let lab = Lab::new(Arc::new(Db::open(":memory:").unwrap()), Hub::new(), cfg(), Some(dir.clone()));
        assert!(lab.start_compare("nonsense".into(), 0, crate::rpc::now_ms()).contains("Unknown lane"));
        assert!(lab.start_compare("momentum".into(), 0, crate::rpc::now_ms()).contains("started"));
        for _ in 0..200 {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            if !lab.view().running {
                break;
            }
        }
        let v = lab.view();
        let c = v.exit_compare.clone().expect("the comparison is in the view");
        assert!(v.error.is_empty() && c.lane == "momentum" && c.rows.len() == 3, "{v:?}");
        assert_eq!(c.rows[0].trades, c.rows[1].trades);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_lab_run_with_no_recordings_says_why_and_stops() {
        let dir = std::env::temp_dir().join(format!("ct-lab-empty-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let lab = Lab::new(Arc::new(Db::open(":memory:").unwrap()), Hub::new(), cfg(), Some(dir.clone()));
        lab.start(LabParams::default(), crate::rpc::now_ms());
        for _ in 0..100 {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            if !lab.view().running && !lab.view().error.is_empty() {
                break;
            }
        }
        let v = lab.view();
        assert!(v.error.contains("No recorded files"), "{}", v.error);
        assert!(!v.running);
        let off = Lab::new(Arc::new(Db::open(":memory:").unwrap()), Hub::new(), cfg(), None);
        off.start(LabParams::default(), crate::rpc::now_ms());
        for _ in 0..100 {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            if !off.view().running {
                break;
            }
        }
        assert!(off.view().error.contains("recording is off"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_lessons_text_carries_the_scam_checks_report_card_when_there_is_one() {
        let card = crate::signal_card::SignalCard { coins: 3, window_mins: 15, min_judged: 20, rows: vec![crate::signal_card::SignalStat { signal: "botted_chart".into(), name: "Botted chart".into(), measured: 3, verdict: "Never fired".into(), ..Default::default() }], ..Default::default() };
        let t = lessons_text(&LabView { signal_card: Some(card), limits: LIMITS.into(), ..Default::default() });
        assert!(t.contains("## Scam checks report card") && t.contains("| Botted chart | 3 |"), "{t}");
        assert!(!lessons_text(&LabView::default()).contains("report card"));
    }

    #[test]
    fn the_lessons_text_has_the_table_and_the_upper_bound_warning() {
        let row = LabLane { lane: "grad-confirm".into(), name: "Graduation confirm".into(), delay_ms: 1000, board: leaderboard::board(&[], 30, 500), slow_delay_ms: 2500, slow: leaderboard::board(&[], 30, 500), coins: 10, rejected: 9, skipped_gap: 0, skipped_other: 0, failed_buys: 0, cost_rejected: 0, near_grad_skips: 0, drift_signals: 0, drift_1s_pct: 0.0, drift_25s_pct: 0.0, holdout_ok: false, holdout_note: String::new(), cheap: None, vs_control: None };
        let t = lessons_text(&LabView { lanes: vec![row], limits: LIMITS.into(), range: "2026-11-27 to 2026-11-28".into(), ..Default::default() });
        assert!(t.contains("| Graduation confirm |") && t.contains("Not enough trades") && t.contains("upper bound"), "{t}");
    }

    #[test]
    fn lane_labels_are_plain_and_cover_every_lane() {
        for l in backtest::LANES {
            assert_ne!(lane_label(l), l, "{l} needs a plain name");
        }
    }
}
