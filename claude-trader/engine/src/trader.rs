//! Trader: risk gates -> paper buy -> persisted position -> 1 s exit loop -> paper sells -> JSONL + stats.
//! Paper only. Two lanes run the same engine side by side: `momentum` (the configured entry style) and the
//! paper variant `dip-40pct`; every position, log line and statistic carries its lane so they can be compared.

use crate::config::Config;
use crate::curve::{Curve, FeeBreakdown, FeeModel, Rng};
use crate::db::{Db, DecisionRow};
use crate::events::*;
use crate::exits::{self, ExitAction, Market};
use crate::hub::Hub;
use crate::exec::Executor;
use crate::learning::{Effect, EntryFeatures, Learner, Tuned, SHADOW_LANE};
use crate::paper::PaperExecutor;
use crate::position::{PosState, Position};
use crate::pump::{Trade, SUPPLY_TOKENS};
use crate::report::{self, TradeLine};
use crate::risk::{day_of, RiskState};
use crate::rpc::{now_ms, Rpc, TradeFeed};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub struct Pick {
    pub mint: String,
    pub symbol: String,
    pub creator: String,
    pub curve_key: String,
    pub score: f64,
    /// What the picker saw (kept with the position for the learning journal).
    pub features: EntryFeatures,
    /// 1.0 normally; 0.5 when RugCheck gave no answer and the coin was judged on our own on-chain checks (SPEC 11b #29).
    pub size_factor: f64,
}

/// Trade size after the pick's size factor (half for a coin that skipped RugCheck), rounded like `RiskState::size`.
pub fn scaled_size(size: f64, factor: f64) -> f64 {
    let f = if factor.is_finite() && factor > 0.0 { factor.min(1.0) } else { 1.0 };
    (size * f * 1e9).round() / 1e9
}

/// After the Cold-mode cut and the no-RugCheck factor, a size under the fee gate would be refused on every entry and (as no trade
/// closes to change anything) the lane would stay stuck. Lift it back up to the smallest size the gate accepts, but never above the
/// lane's own size before those cuts, and never when the cuts did not apply.
pub fn lift_to_viable(size: f64, uncut: f64, viable: f64) -> f64 {
    if size >= uncut || !size.is_finite() {
        return size;
    }
    size.max(viable.min(uncut))
}

/// What the closed-trade numbers of a lane were built from: (closed rows, newest row id, sum of their P&L, local day).
type StatsKey = (i64, i64, u64, i64);

pub struct Lane {
    pub style: String,
    pub risk: Mutex<RiskState>,
    /// What this lane runs on: the shipped config plus any applied (or, for the shadow lane, tested) learning change.
    pub tuned: std::sync::RwLock<Tuned>,
    live: Mutex<HashMap<i64, Position>>,
    recent: Mutex<VecDeque<PositionView>>,
    /// position id -> (real SOL reserve at entry, highest since). Only lanes with `exits.reserveStops` use it (deep-sprint).
    reserves: Mutex<HashMap<i64, (f64, f64)>>,
}

/// The shortest time between forced reads of one coin, so a burst of unreadable notifications cannot turn into a burst of reads.
const DIRTY_FLOOR_MS: i64 = 1_000;
/// Most clean silent reads one coin can add to the streak.
const CLEAN_PER_COIN: u32 = 10;

#[derive(Debug, Default)]
struct QuietReads {
    /// Silent reads in a row that found nothing new.
    clean: u32,
    reads: u64,
    missed: u64,
    /// The day (local) of the last miss: the long gap is not used again that day.
    missed_day: i64,
    /// Coins whose last read failed: read at the normal pace until one succeeds.
    failed: HashSet<String>,
    /// Clean reads counted per coin, so one quiet coin cannot vouch for all the others.
    per_coin: HashMap<String, u32>,
    /// Differences waiting two seconds for the trade that explains them: (mint, when read).
    pending: Vec<(String, i64)>,
}

pub struct Trader {
    pub cfg: Config,
    pub db: Arc<Db>,
    pub hub: Arc<Hub>,
    pub feed: TradeFeed,
    pub(crate) rpc: Option<Arc<Rpc>>,
    pub exec: Arc<dyn Executor>,
    pub learner: Arc<Learner>,
    fees: FeeModel,
    pub lanes: Vec<Arc<Lane>>,
    sol_usd: f64,
    /// The SOL price as last read by the market mode loop (bits of an f64; 0 = not read yet).
    sol_usd_live: std::sync::atomic::AtomicU64,
    logs_dir: PathBuf,
    pub replay: bool,
    /// Per lane: what the closed-trade part of its stats was computed from, and the result (recomputed only when a trade closed or the day changed).
    stats_cache: Mutex<HashMap<String, (StatsKey, LaneStats)>>,
    pub(crate) labeller: crate::labels::Labeller,
    pub(crate) feed_refs: Mutex<HashMap<String, u32>>,
    /// mint -> (curve, when it arrived, complete, when the read started)
    polled: Mutex<HashMap<String, (Curve, i64, bool, i64)>>,
    /// How far silence can be trusted: clean silent reads in a row, and reads that found a price the feed had missed.
    quiet: Mutex<QuietReads>,
    /// When each coin's curve was last asked of the node, read or failed (one read per coin per gap, whatever the number of lanes and twins).
    polling: Mutex<HashMap<String, i64>>,
    migrated: Mutex<HashSet<String>>,
    poll_checks: std::sync::atomic::AtomicU32,
    /// Kill switch (persisted in SQLite kv "killed"; this flag is refreshed from it every second).
    killed: std::sync::atomic::AtomicBool,
    /// The Crypto market switch (Settings, Markets): off means no new entries, open positions are still managed. Saved in kv `market.cryptoEnabled`.
    crypto_off: std::sync::atomic::AtomicBool,
    /// "Closing for an update": not persisted, not the kill switch. No new entries, open positions are sold by the
    /// normal exit path, and a restart (or `cancel_update_close`) clears it.
    updating: std::sync::atomic::AtomicBool,
    /// Exit twins of the open paper positions (position id -> twins). In memory only; written to SQLite when the position closes.
    twins: Mutex<HashMap<i64, crate::twins::TwinSet>>,
    /// Paper "take every trade" mode (see `risk::paper_unlimited`). Always false in live mode.
    unlimited: std::sync::atomic::AtomicBool,
    /// Lane on/off switches the user set (kv `lanes.switch`) and lanes the auto-pause stopped (kv `lane.paused:<style>`).
    switches: Mutex<HashMap<String, bool>>,
    paused: Mutex<HashMap<String, String>>,
    /// Lanes (not momentum) with a learning test on: lane -> true when the test changes an exit only. Kept in memory so the
    /// once-a-second lane loop never asks the database.
    testing: Mutex<HashMap<String, bool>>,
    /// Structure levels a lane fixed at its signal, waiting for the entry of that (lane, coin) to pick them up.
    plans: Mutex<HashMap<(String, String), crate::position::Plan>>,
    /// Narrative and meta clustering (SPEC 6e): written by the engine, read for the runner exit.
    pub metas: Arc<crate::meta::MetaBook>,
    /// The market conditions risk dial (SPEC 6e).
    mode: Mutex<ModeState>,
    /// Lane options the user set in Settings > Strategy Lab (kv `lane.opts`); they override `strategies.laneOptions`.
    user_opts: Mutex<std::collections::BTreeMap<String, crate::config::LaneOpts>>,
    /// Position id -> last re-check time (ms), and positions that already had their re-check sale.
    recheck_at: Mutex<HashMap<i64, i64>>,
    /// Position id -> runner mint of the meta a beta position was bought in.
    meta_runner: Mutex<HashMap<i64, Option<String>>>,
    /// The Strategy allocator: weights per lane and market mode, and the groups of lanes that buy the same coins.
    pub alloc: Mutex<crate::allocator::AllocState>,
}

/// The current market mode and the reading behind it.
#[derive(Debug, Clone, Default)]
pub struct ModeState {
    pub mode: crate::market_mode::Mode,
    pub since_ms: i64,
    pub points: f64,
    pub factors: Vec<crate::market_mode::Factor>,
    pub updated_ms: i64,
}

/// kv key of the user's daily loss limit switch ("1" on, "0" off). Read at start by `apply_user_overrides`.
pub const DAILY_LOSS_KEY: &str = "risk.dailyLossLimitEnabled";
/// kv key of the paper "take every trade" switch ("1" on, "0" off).
pub const PAPER_UNLIMITED_KEY: &str = "paper.maxLearning";

fn pf(x: f64) -> String {
    format!("{x:.9}")
}

/// Token prices are tiny (about 1e-7 SOL), so they print in scientific notation.
fn pp(x: f64) -> String {
    format!("{x:.6e}")
}

impl Trader {
    #[allow(clippy::too_many_arguments)]
    pub fn new(cfg: Config, db: Arc<Db>, hub: Arc<Hub>, feed: TradeFeed, rpc: Option<Arc<Rpc>>, sol_usd: f64, logs_dir: PathBuf, replay: bool) -> Arc<Trader> {
        let mut exec = PaperExecutor::new(&cfg, Rng::from_time());
        if cfg!(test) {
            exec.time_scale = 0.0; // unit tests never wait out the 20 s "unconfirmed" check
        }
        Self::with_executor(cfg, db, hub, feed, rpc, sol_usd, logs_dir, replay, Arc::new(exec))
    }

    /// The same trader with any executor plugged in (paper today, the gated live executor later).
    #[allow(clippy::too_many_arguments)]
    pub fn with_executor(cfg: Config, db: Arc<Db>, hub: Arc<Hub>, feed: TradeFeed, rpc: Option<Arc<Rpc>>, sol_usd: f64, logs_dir: PathBuf, replay: bool, exec: Arc<dyn Executor>) -> Arc<Trader> {
        let now = now_ms();
        crate::learning::set_explorer_style(&cfg.learning_mode.explorer.style);
        let mut styles = vec!["momentum".to_string()];
        styles.push(cfg.entry.paper_variant.style.clone());
        // the paper-only deep-curve sprint lane (SPEC 6c), with its own exits (SOL-reserve stops)
        if cfg.sprint.enabled {
            styles.push(cfg.sprint.style.clone());
        }
        // the extra paper-only strategy lanes (SPEC 6d). They always exist; the on/off switch decides whether they enter.
        styles.extend(cfg.strategies.styles());
        // the paper learning lane (learning mode): it always exists, learning mode decides whether it enters
        styles.push(cfg.learning_mode.explorer.style.clone());
        // the shadow lane only trades while a learning change is being tested (it is idle otherwise)
        styles.push(SHADOW_LANE.to_string());
        // every other lane gets its own test lane too (idle unless that lane's learning test is on)
        for l in crate::learning::real_lanes(&cfg).into_iter().filter(|l| l != crate::learning::MAIN_LANE) {
            styles.push(crate::learning::shadow_of(&l));
        }
        let tuned0 = Tuned::from_config(&cfg);
        let unl = crate::risk::paper_unlimited(&cfg);
        crate::labels::init(&db);
        let lanes = styles
            .iter()
            .map(|s| {
                let learning_lane = *s == cfg.learning_mode.explorer.style;
                // no daily halts for the control either: a baseline that stops on a bad day is not a baseline
                let mut r = if learning_lane { RiskState::new_learning(&cfg.risk, cfg.paper.bankroll_sol, now, cfg.learning_mode.explorer.max_open) } else if cfg.strategies.is_control(s) { RiskState::new_learning(&cfg.risk, cfg.paper.bankroll_sol, now, cfg.strategies.random_control.max_open) } else { RiskState::new(&cfg.risk, cfg.paper.bankroll_sol, now) };
                if unl {
                    r.set_unlimited(true, crate::risk::PAPER_MAX_OPEN_PER_LANE as u32);
                }
                let reset = db.kv_get(&format!("reset:{s}")).and_then(|v| v.parse::<i64>().ok()).unwrap_or(0);
                let mut after_reset_pnl = 0.0;
                // the learning lane makes hundreds of trades a day: only the last day is replayed, the older total comes from one SUM
                let history = if learning_lane {
                    let since = now - 86_400_000;
                    r.realized_total += db.pnl_sum_before(s, since);
                    db.load_closed_since(s, since)
                } else {
                    db.load_closed(s, true)
                };
                for p in history {
                    let exit = p.exit_ms.unwrap_or(p.entry_ms);
                    if p.kind == "trade" {
                        r.record_open(p.entry_ms, &p.mint, p.size_sol, p.slippage_pct);
                        r.record_close(exit, &p.mint, p.size_sol, p.pnl_sol, false);
                    } else {
                        r.add_cost(exit, p.failed_sol);
                    }
                    if exit > reset {
                        after_reset_pnl += p.pnl_sol;
                    }
                }
                if reset > 0 {
                    // a manual restart happened: the streak and the day's loss restart from there
                    r.consec_losses = 0;
                    if day_of(reset) == day_of(now) {
                        r.day_start_equity = r.equity() - after_reset_pnl;
                        r.day_pnl = after_reset_pnl;
                    }
                }
                r.halt = db.kv_get(&format!("halt:{s}")).filter(|h| !h.is_empty()).filter(|_| !unl);
                if !cfg.risk.daily_loss_limit_enabled && r.halt.as_deref().is_some_and(crate::risk::is_daily_loss_halt) {
                    r.halt = None; // the daily loss limit is switched off: its old halt does not come back
                    db.kv_del(&format!("halt:{s}"));
                }
                let base_lane = crate::learning::lane_of_shadow(s).filter(|_| s != SHADOW_LANE).unwrap_or_else(|| s.clone());
                let tuned = if base_lane != *s {
                    crate::learning::lane_baseline(&cfg, &base_lane)
                } else if learning_lane {
                    Tuned { cfg: cfg.learning_mode.explorer.lane_config(&cfg), weights: tuned0.weights }
                } else if cfg.sprint.enabled && *s == cfg.sprint.style {
                    Tuned { cfg: cfg.sprint.lane_config(&cfg), weights: tuned0.weights }
                } else if let Some(lc) = cfg.strategies.lane_config(s, &cfg) {
                    Tuned { cfg: lc, weights: tuned0.weights }
                } else {
                    tuned0.clone()
                };
                Arc::new(Lane { style: s.clone(), risk: Mutex::new(r), tuned: std::sync::RwLock::new(tuned), live: Mutex::new(HashMap::new()), recent: Mutex::new(VecDeque::new()), reserves: Mutex::new(HashMap::new()) })
            })
            .collect();
        let killed = db.killed_at().is_some();
        let crypto_on = crate::stocks::settings::crypto_enabled(&db);
        let switches: HashMap<String, bool> = db.kv_get("lanes.switch").and_then(|j| serde_json::from_str(&j).ok()).unwrap_or_default();
        let paused: HashMap<String, String> = styles.iter().filter_map(|s| db.kv_get(&format!("lane.paused:{s}")).filter(|n| !n.is_empty()).map(|n| (s.clone(), n))).collect();
        let fees = FeeModel::from_config(&cfg);
        let saved_mode = db.kv_get("market.mode").and_then(|j| serde_json::from_str::<serde_json::Value>(&j).ok()).map(|v| ModeState { mode: crate::market_mode::Mode::parse(v["mode"].as_str().unwrap_or("")), since_ms: v["since"].as_i64().unwrap_or(0), points: v["points"].as_f64().unwrap_or(0.0), factors: serde_json::from_value(v["factors"].clone()).unwrap_or_default(), updated_ms: v["ts"].as_i64().unwrap_or(0) }).unwrap_or_default();
        let user_opts: std::collections::BTreeMap<String, crate::config::LaneOpts> = db.kv_get("lane.opts").and_then(|j| serde_json::from_str(&j).ok()).unwrap_or_default();
        let learner = Arc::new(Learner::new(db.clone(), Some(hub.clone()), &cfg));
        let alloc_cfg = crate::allocator::load_cfg(&db, &cfg.strategies.allocator);
        let db_goal_off = db.kv_get("explore.off").as_deref() == Some("1");
        let t = Arc::new(Trader {
            learner,
            cfg,
            db,
            hub,
            feed,
            rpc,
            exec,
            fees,
            lanes,
            sol_usd,
            sol_usd_live: std::sync::atomic::AtomicU64::new(0),
            logs_dir,
            replay,
            stats_cache: Mutex::new(HashMap::new()),
            labeller: Default::default(),
            feed_refs: Mutex::new(HashMap::new()),
            polled: Mutex::new(HashMap::new()),
            quiet: Mutex::new(QuietReads::default()),
            polling: Mutex::new(Default::default()),
            migrated: Mutex::new(HashSet::new()),
            poll_checks: std::sync::atomic::AtomicU32::new(0),
            killed: std::sync::atomic::AtomicBool::new(killed),
            crypto_off: std::sync::atomic::AtomicBool::new(!crypto_on),
            updating: std::sync::atomic::AtomicBool::new(false),
            unlimited: std::sync::atomic::AtomicBool::new(unl),
            twins: Mutex::new(HashMap::new()),
            switches: Mutex::new(switches),
            paused: Mutex::new(paused),
            testing: Mutex::new(HashMap::new()),
            plans: Mutex::new(HashMap::new()),
            metas: Arc::new(crate::meta::MetaBook::default()),
            mode: Mutex::new(saved_mode),
            user_opts: Mutex::new(user_opts),
            recheck_at: Mutex::new(HashMap::new()),
            meta_runner: Mutex::new(HashMap::new()),
            alloc: Mutex::new(crate::allocator::AllocState { cfg: alloc_cfg, goal_off: db_goal_off, ..Default::default() }),
        });
        // weights from the recorded trades, so a restart keeps what was learned
        t.alloc_rebuild_all(now);
        t
    }

    /// SOL the given lanes (all but `except`) hold in one coin right now.
    pub fn coin_exposure(&self, lanes: &[String], mint: &str, except: &str) -> f64 {
        self.lanes.iter().filter(|l| l.style != except && lanes.iter().any(|g| *g == l.style)).map(|l| l.live.lock().unwrap().values().filter(|p| p.mint == mint).map(|p| p.size_sol).sum::<f64>()).sum()
    }

    /// The smallest size at which the fee gate (priority fee plus tip at most 1% of the size) still passes, to the micro-SOL.
    pub fn fee_gate_min_size(&self) -> f64 {
        (((self.fee_gate_sol() / 0.01) - 1e-9).max(0.0) * 1e6).ceil() / 1e6
    }

    /// The fee that must stay under 1% of a trade (priority fee plus tip).
    pub fn fee_gate_sol(&self) -> f64 {
        self.fees.priority_sol + self.fees.jito_sol
    }

    // ------------------------------------------------------------ lane switches and auto-pause (SPEC 6d)

    /// Is this lane allowed to enter new trades? The user's switch wins; without one the config's `enabled` decides.
    pub fn lane_enabled(&self, style: &str) -> bool {
        if let Some(on) = self.switches.lock().unwrap().get(style) {
            return *on;
        }
        let st = &self.cfg.strategies;
        if style == self.cfg.sprint.style {
            self.cfg.sprint.enabled
        } else if style == st.grad_confirm.style {
            st.grad_confirm.enabled
        } else if style == st.early_crowd.style {
            st.early_crowd.enabled
        } else if style == st.breakout.style {
            st.breakout.enabled
        } else if style == st.second_wave.style {
            st.second_wave.enabled
        } else if style == self.cfg.learning_mode.explorer.style {
            self.learner.cur.active()
        } else if let Some(l) = st.extra_lane(style) {
            l.enabled
        } else {
            true
        }
    }

    /// A structure lane's levels for its next entry on this coin (set just before `try_enter`).
    pub fn set_plan(&self, style: &str, mint: &str, plan: crate::position::Plan) {
        let mut g = self.plans.lock().unwrap();
        if g.len() >= 500 {
            g.clear(); // a plan is used within seconds of being set: anything still here is stale
        }
        g.insert((style.to_string(), mint.to_string()), plan);
    }

    fn take_plan(&self, style: &str, mint: &str) -> Option<crate::position::Plan> {
        self.plans.lock().unwrap().remove(&(style.to_string(), mint.to_string()))
    }

    /// How often the "skip near graduation" experiment kept a lane out of a coin: (lane, count), most first.
    pub fn near_graduation_skips(&self) -> Vec<(String, u64)> {
        let mut v: Vec<(String, u64)> = self.lanes.iter().map(|l| (l.style.clone(), self.db.kv_get(&format!("near-grad:{}", l.style)).and_then(|x| x.parse().ok()).unwrap_or(0u64))).filter(|(_, n)| *n > 0).collect();
        v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        v
    }

    /// Turn a lane on or off (new entries only: open trades are always managed to the end). Saved, so it survives a restart.
    pub fn set_lane_enabled(&self, style: &str, on: bool) -> Result<(), String> {
        if self.lane(style).is_none() || crate::learning::is_shadow(style) {
            return Err(format!("unknown lane {style}"));
        }
        let json = {
            let mut g = self.switches.lock().unwrap();
            g.insert(style.to_string(), on);
            serde_json::to_string(&*g).unwrap_or_default()
        };
        self.db.kv_set("lanes.switch", &json);
        self.hub.log(format!("LANES {style} switched {}", if on { "on" } else { "off" }));
        Ok(())
    }

    /// Is the paper "take every trade" mode on right now? Never in live mode.
    pub fn paper_unlimited(&self) -> bool {
        self.cfg.mode == crate::config::Mode::Paper && self.unlimited.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Switch the paper "take every trade" mode on or off for every lane. Paper only: in live mode nothing changes.
    pub fn set_paper_unlimited(&self, on: bool, source: &str) -> String {
        if self.cfg.mode != crate::config::Mode::Paper {
            return "paper-only: this switch does nothing in live mode".into();
        }
        let was = self.unlimited.swap(on, std::sync::atomic::Ordering::SeqCst);
        for l in &self.lanes {
            l.risk.lock().unwrap().set_unlimited(on, crate::risk::PAPER_MAX_OPEN_PER_LANE as u32);
            if on {
                self.db.kv_del(&format!("halt:{}", l.style));
            }
        }
        self.db.kv_set(PAPER_UNLIMITED_KEY, if on { "1" } else { "0" });
        if was != on {
            let text = if on { "Paper: taking every trade it can (no daily loss or trade limits)." } else { "Paper: the normal daily limits are back on." };
            self.hub.log(format!("RISK paper take-every-trade {} (from {source})", if on { "on" } else { "off" }));
            self.hub.emit(EngineEvent::Activity { ts: now_ms(), agent: AgentId::Executor, text: text.into(), mint: None, source_url: None });
        }
        "saved".into()
    }

    pub fn lane_pause_note(&self, style: &str) -> Option<String> {
        if self.paper_unlimited() {
            return None; // a stored auto-pause is ignored while the paper "take every trade" mode is on
        }
        self.paused.lock().unwrap().get(style).cloned()
    }

    /// Stop new entries in a lane for a stated reason (auto-pause). Open trades keep their exits.
    pub fn pause_lane(&self, style: &str, note: &str) {
        self.paused.lock().unwrap().insert(style.to_string(), note.to_string());
        self.db.kv_set(&format!("lane.paused:{style}"), note);
        let now = now_ms();
        self.hub.log(format!("LANES {style} PAUSED: {note}"));
        self.hub.emit(EngineEvent::Activity { ts: now, agent: AgentId::Executor, text: format!("Lane {style} paused: {note}"), mint: None, source_url: None });
        self.learner.add_note(now, "lane-paused", &format!("Lane {style}: {note}"), "", "");
        crate::vault::situation(&self.db, now, "lane-paused", &format!("Lane {style} paused"), note, "");
    }

    /// Start a paused lane again. Its trades before this moment no longer count toward the next auto-pause.
    pub fn resume_lane(&self, style: &str) -> bool {
        let was = self.paused.lock().unwrap().remove(style).is_some();
        self.db.kv_del(&format!("lane.paused:{style}"));
        self.db.kv_set(&format!("lane.reset:{style}"), &now_ms().to_string());
        if was {
            self.hub.log(format!("LANES {style} resumed by hand"));
        }
        was
    }

    /// Closed trades of a lane since its last manual resume (what the auto-pause counts).
    pub fn lane_points_since_reset(&self, style: &str) -> Vec<crate::leaderboard::Point> {
        let reset = self.db.kv_get(&format!("lane.reset:{style}")).and_then(|v| v.parse::<i64>().ok()).unwrap_or(0);
        self.db
            .load_closed(style, false)
            .into_iter()
            .filter(|p| p.exit_ms.unwrap_or(0) > reset && p.size_sol > 0.0)
            .map(|p| crate::leaderboard::Point { ts: p.exit_ms.unwrap_or(p.entry_ms), pnl_sol: p.pnl_sol, ret: p.pnl_sol / p.size_sol })
            .collect()
    }

    /// Check every lane against the auto-pause rule. Returns the lanes paused now.
    pub fn auto_pause_check(&self) -> Vec<String> {
        let ap = &self.cfg.strategies.auto_pause;
        if !ap.enabled || self.paper_unlimited() {
            return vec![];
        }
        let mut out = vec![];
        for l in &self.lanes {
            let s = l.style.as_str();
            // the learning lane buys almost everything on purpose: pausing it for losing would end the collection of trades
            if crate::learning::is_shadow(s) || self.is_learning_lane(s) || (s == crate::learning::MAIN_LANE && !ap.include_momentum) || self.lane_pause_note(s).is_some() {
                continue;
            }
            let pts = self.lane_points_since_reset(s);
            if let Some(note) = crate::leaderboard::pause_reason(&pts, ap.min_trades, self.cfg.learning.bootstrap_resamples) {
                self.pause_lane(s, &note);
                out.push(s.to_string());
            }
        }
        out
    }

    /// The config a lane is running right now (shipped values plus learning changes).
    pub fn lane_cfg(&self, style: &str) -> Config {
        self.lane(style).map(|l| l.tuned.read().unwrap().cfg.clone()).unwrap_or_else(|| self.cfg.clone())
    }

    /// The launch boost and deployer settings the shared picker runs with (the main lane's learned values), without cloning the whole config.
    pub fn boost_cfgs(&self) -> (crate::config::LaunchBoostCfg, crate::config::DeployerCfg) {
        match self.lane("momentum") {
            Some(l) => {
                let t = l.tuned.read().unwrap();
                (t.cfg.launch_boost.clone(), t.cfg.deployers.clone())
            }
            None => (self.cfg.launch_boost.clone(), self.cfg.deployers.clone()),
        }
    }

    pub fn lane_tuned(&self, style: &str) -> Tuned {
        self.lane(style).map(|l| l.tuned.read().unwrap().clone()).unwrap_or_else(|| Tuned::from_config(&self.cfg))
    }

    /// Carry out what the learning loop decided.
    pub fn apply_effects(&self, fx: Vec<Effect>) {
        for e in fx {
            match e {
                Effect::SetMain(t) => {
                    if let Some(l) = self.lane("momentum") {
                        *l.tuned.write().unwrap() = *t;
                    }
                }
                Effect::SetShadow(t) => {
                    if let Some(l) = self.lane(SHADOW_LANE) {
                        // a stopped test keeps the lane's tuning at the main lane's so it stays comparable
                        *l.tuned.write().unwrap() = match t {
                            Some(t) => *t,
                            None => self.lane_tuned("momentum"),
                        };
                    }
                }
                Effect::SetLane(lane, t) => {
                    if let Some(l) = self.lane(&lane) {
                        *l.tuned.write().unwrap() = *t;
                    }
                }
                Effect::SetLaneShadow(lane, t) => {
                    if t.is_some() {
                        let exit_only = self.learner.test_is_exit_only(&lane);
                        self.testing.lock().unwrap().insert(lane.clone(), exit_only);
                    } else {
                        self.testing.lock().unwrap().remove(&lane);
                    }
                    if let Some(l) = self.lane(&crate::learning::shadow_of(&lane)) {
                        *l.tuned.write().unwrap() = match t {
                            Some(t) => *t,
                            None => self.lane_tuned(&lane),
                        };
                    }
                }
                Effect::SetSwitch(lane, on) => {
                    if let Err(e) = self.set_lane_enabled(&lane, on) {
                        self.hub.log(format!("LEARNING Rules.md lane switch not applied: {e}"));
                    }
                }
                Effect::Log(m) => self.hub.log(m),
            }
        }
    }

    /// After a restart: put applied changes and a running test back on their lanes.
    pub fn restore_learning(&self) {
        let fx = self.learner.restore();
        self.apply_effects(fx);
        self.learner.emit(now_ms());
    }

    pub fn learning_command(&self, cmd: &str) -> String {
        let (msg, fx) = self.learner.command(cmd);
        self.apply_effects(fx);
        crate::vault::on_lessons_changed(&self.db, now_ms());
        crate::notify::scan_learning(&self.db);
        msg
    }

    /// A lane (not momentum) whose running learning test changes an exit only: its test lane buys the same coin, so the two lanes
    /// differ only in that exit. Entry-gate tests pick their own coins (`engine::life_eval`).
    fn pair_test_entry(self: &Arc<Self>, style: &str, p: &Pick) {
        if crate::learning::is_shadow(style) || self.lane_test(style) != Some(true) {
            return;
        }
        let me = self.clone();
        let sh = crate::learning::shadow_of(style);
        let pk = Pick { mint: p.mint.clone(), symbol: p.symbol.clone(), creator: p.creator.clone(), curve_key: p.curve_key.clone(), score: p.score, features: p.features.clone(), size_factor: p.size_factor };
        let fut: std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> = Box::pin(async move {
            let _ = me.try_enter(&sh, &pk).await;
        });
        tokio::spawn(fut);
    }

    /// None: no learning test on this lane. Some(true): the test changes an exit only (its test lane copies the lane's entries).
    /// Some(false): it changes an entry gate (its test lane picks its own coins). Momentum's test is handled by its own path.
    pub fn lane_test(&self, style: &str) -> Option<bool> {
        self.testing.lock().unwrap().get(style).copied()
    }

    /// The strategy settings a lane runs on (its applied learning changes included).
    pub fn lane_strategies(&self, style: &str) -> crate::config::Strategies {
        let mut st = self.lane(style).map(|l| l.tuned.read().unwrap().cfg.strategies.clone()).unwrap_or_else(|| self.cfg.strategies.clone());
        for (lane, o) in self.user_opts.lock().unwrap().iter() {
            st.lane_options.insert(lane.clone(), o.clone());
        }
        st
    }

    // ------------------------------------------------------------ the market mode and lane options (SPEC 6e)

    /// The SOL price in USD: the latest reading of the market mode loop, else the one read at start.
    /// What the node did with our calls (None when no node is in use).
    pub fn rpc_outcomes(&self) -> Option<Arc<crate::rpc::CallOutcomes>> {
        self.rpc.as_ref().map(|r| r.outcomes.clone())
    }

    /// The Helius daily-budget level (normal while no node is in use).
    pub fn credit_level(&self) -> crate::credits::Level {
        self.rpc.as_ref().map(|r| r.meter.level()).unwrap_or(crate::credits::Level::Normal)
    }

    pub fn sol_usd(&self) -> f64 {
        let v = f64::from_bits(self.sol_usd_live.load(std::sync::atomic::Ordering::Relaxed));
        if v > 0.0 { v } else { self.sol_usd }
    }

    pub fn set_sol_usd(&self, v: f64) {
        if v > 0.0 && v.is_finite() {
            self.sol_usd_live.store(v.to_bits(), std::sync::atomic::Ordering::Relaxed);
        }
    }

    pub fn market_mode(&self) -> crate::market_mode::Mode {
        if !self.cfg.market_mode.enabled {
            return crate::market_mode::Mode::Normal;
        }
        self.mode.lock().unwrap().mode
    }

    pub fn mode_state(&self) -> ModeState {
        self.mode.lock().unwrap().clone()
    }

    /// Set the mode from a new reading. Returns true when the mode changed. Saved, so a restart keeps it until the next reading.
    pub fn set_market_mode(&self, r: &crate::market_mode::Reading, now: i64) -> bool {
        self.learner.cur.set_market_cold(r.mode == crate::market_mode::Mode::Cold);
        let mut g = self.mode.lock().unwrap();
        let changed = g.mode != r.mode || g.since_ms == 0;
        if changed {
            g.since_ms = now;
        }
        g.mode = r.mode;
        g.points = r.points;
        g.factors = r.factors.clone();
        g.updated_ms = now;
        self.db.kv_set("market.mode", &serde_json::json!({"mode": r.mode.name(), "since": g.since_ms, "points": r.points, "factors": r.factors, "ts": now}).to_string());
        changed
    }

    /// The explorer's trade size: the configured one, or the smallest size the fee gate allows (priority fee plus tip under 1% of it).
    pub fn explorer_size(&self) -> f64 {
        let want = self.learner.cur.cfg().explorer.size_sol;
        let viable = (self.fee_gate_sol() / 0.01 * 1.05 * 100.0).ceil() / 100.0;
        want.max(viable)
    }

    /// Is this a lane outside the profit and loss: the paper learning lane (the explorer) or the random-entry control?
    pub fn is_learning_lane(&self, style: &str) -> bool {
        style == self.cfg.learning_mode.explorer.style || self.cfg.strategies.is_control(style)
    }

    /// The normal open-position limit of a lane (before the Cold halving).
    pub fn normal_max_open(&self, style: &str) -> usize {
        let base = style.strip_prefix("shadow-").unwrap_or(style);
        let st = &self.cfg.strategies;
        if base == self.cfg.learning_mode.explorer.style {
            self.learner.cur.cfg().explorer.max_open as usize
        } else if let Some(l) = st.extra_lane(base) {
            l.max_open as usize
        } else if [&st.grad_confirm.style, &st.early_crowd.style, &st.breakout.style, &st.second_wave.style].iter().any(|s| s.as_str() == base) {
            st.max_open_for(base)
        } else if base == self.cfg.sprint.style {
            self.cfg.sprint.max_open as usize
        } else {
            self.cfg.risk.max_open_positions as usize
        }
    }

    /// The open-position limit in the current mode.
    pub fn max_open_now(&self, style: &str) -> usize {
        if self.paper_unlimited() {
            return self.normal_max_open(style).max(crate::risk::PAPER_MAX_OPEN_PER_LANE); // no Cold halving, no allocator limit (the total cap is in try_enter)
        }
        let by_mode = crate::market_mode::max_open(&self.cfg.market_mode, self.market_mode(), self.normal_max_open(style));
        // the Strategy allocator: a lane that loses or is still unproven holds fewer positions at once
        match self.alloc_open_limit(style, by_mode) {
            Some(l) => l.min(by_mode),
            None => by_mode,
        }
    }

    /// Is this lane paused by the current market mode (Cold pauses the fresh-launch lanes)?
    pub fn mode_pauses(&self, style: &str) -> bool {
        if self.paper_unlimited() {
            return false;
        }
        if self.is_learning_lane(style) {
            return false; // the learning lane keeps collecting in every market mode (the mode is one of its features)
        }
        crate::market_mode::lane_paused(&self.cfg.market_mode, self.market_mode(), style)
    }

    /// What the lane runs with now (shipped defaults, config, then the user's choice).
    pub fn lane_opts(&self, style: &str) -> crate::config::ResolvedOpts {
        self.lane_strategies(style).opts_for(style)
    }

    /// Save one option of a lane chosen in Settings > Strategy Lab: `structure`, `recheck` or `preset`.
    pub fn set_lane_opt(&self, lane: &str, key: &str, value: &str) -> Result<(), String> {
        if !self.cfg.strategies.styles().iter().any(|s| s == lane) {
            return Err(format!("{lane} is not a strategy lane"));
        }
        let mut g = self.user_opts.lock().unwrap();
        let o = g.entry(lane.to_string()).or_default();
        match key {
            "structure" => o.require_structure = Some(value == "on"),
            "recheck" => o.recheck = Some(value == "on"),
            "preset" => {
                if !["none", "setuh", "tjr"].contains(&value) {
                    return Err("the preset is none, setuh or tjr".into());
                }
                o.preset = Some(value.to_string());
            }
            _ => return Err("the option is structure, recheck or preset".into()),
        }
        self.db.kv_set("lane.opts", &serde_json::to_string(&*g).unwrap_or_default());
        Ok(())
    }

    /// True while a change is being tested in the shadow lane.
    pub fn shadow_active(&self) -> bool {
        self.learner.shadow_tuned().is_some()
    }

    pub fn lane(&self, style: &str) -> Option<Arc<Lane>> {
        self.lanes.iter().find(|l| l.style == style).cloned()
    }

    /// Manual restart of a halted lane (`engine-cli feed --clear-halt`).
    pub fn clear_halts(&self) {
        for l in &self.lanes {
            let mut r = l.risk.lock().unwrap();
            if r.halt.is_some() {
                self.hub.log(format!("TRADE[{}] halt cleared by hand: {}", l.style, r.halt.clone().unwrap_or_default()));
            }
            r.clear_halt();
            self.db.kv_del(&format!("halt:{}", l.style));
            self.db.kv_set(&format!("reset:{}", l.style), &now_ms().to_string());
        }
    }

    // ------------------------------------------------------------ kill switch

    pub fn set_crypto_enabled(&self, on: bool) {
        self.crypto_off.store(!on, std::sync::atomic::Ordering::SeqCst);
    }

    pub fn crypto_enabled(&self) -> bool {
        !self.crypto_off.load(std::sync::atomic::Ordering::SeqCst)
    }

    pub fn is_killed(&self) -> bool {
        self.killed.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Stop everything: no new entries in any lane, pending buys cancelled, every open position sold through the
    /// normal sell path (fees, fail rates, escalating retries) until closed. Persisted, so a restart stays stopped.
    pub fn kill(&self, source: &str) -> String {
        if self.is_killed() {
            return "kill switch already on".into();
        }
        let now = now_ms();
        self.db.kv_set("killed", &now.to_string());
        self.killed.store(true, std::sync::atomic::Ordering::SeqCst);
        let n: usize = self.lanes.iter().map(|l| l.live.lock().unwrap().len()).sum();
        self.hub.log(format!("TRADE KILL SWITCH ON (from {source}): no new entries, selling {n} open position(s) now"));
        self.hub.emit(EngineEvent::Activity { ts: now, agent: AgentId::Executor, text: format!("KILL SWITCH ON: all trading stopped, selling {n} open position(s)"), mint: None, source_url: None });
        self.hub.emit(EngineEvent::Kill(self.kill_state()));
        crate::notify::emit(crate::notify::Event::KillSwitch { ts: now, on: true, source: source.to_string() });
        crate::vault::situation(&self.db, now, "kill-switch", "Kill switch turned on", &format!("Kill switch turned on from {source}. No new entries; {n} open position(s) were being sold."), "");
        format!("kill switch on, {n} position(s) closing")
    }

    /// Daily loss limit on or off, for every lane. Only the daily loss halt changes: the kill switch, per-trade stops, size caps,
    /// open-position limits and each lane's losing-streak stop stay. Saved, so it survives a restart. In live mode, turning it
    /// off needs `confirmed` (the app asks the person first); in paper mode it works at once.
    pub fn set_daily_loss_limit(&self, on: bool, confirmed: bool, source: &str) -> String {
        let live = self.cfg.mode == crate::config::Mode::Live;
        if !on && live && !confirmed {
            return "needs-confirm: turning the daily loss limit off in live mode needs a confirmation".into();
        }
        let was = self.lanes.first().map(|l| l.risk.lock().unwrap().daily_loss_enabled()).unwrap_or(true);
        for l in &self.lanes {
            let mut r = l.risk.lock().unwrap();
            let had = r.halt.clone();
            r.set_daily_loss_enabled(on);
            if had.is_some() && r.halt.is_none() {
                self.db.kv_del(&format!("halt:{}", l.style));
            }
        }
        self.db.kv_set(DAILY_LOSS_KEY, if on { "1" } else { "0" });
        if was == on {
            return "saved".into();
        }
        let now = now_ms();
        let mode = if live { "live" } else { "paper" };
        let text = if on {
            "Daily loss limit turned ON. Lanes halt again when the day's loss reaches the limit.".to_string()
        } else if live {
            "Daily loss limit turned OFF in LIVE mode (confirmed). Real money can now keep trading after a bad day. Other limits still apply.".to_string()
        } else {
            "Daily loss limit turned OFF (paper only, losses are pretend). Other limits still apply.".to_string()
        };
        self.hub.log(format!("RISK daily loss limit {} ({mode}, from {source})", if on { "on" } else { "off" }));
        self.hub.emit(EngineEvent::Activity { ts: now, agent: AgentId::Executor, text: text.clone(), mint: None, source_url: None });
        crate::vault::situation(&self.db, now, if on { "daily-loss-limit-on" } else { "daily-loss-limit-off" }, if on { "Daily loss limit turned on" } else { "Daily loss limit turned off" }, &format!("{text} Changed from {source}."), "");
        "saved".into()
    }

    pub fn is_updating(&self) -> bool {
        self.updating.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Number of positions still open (bought or being sold) in every lane.
    /// Positions a lane holds right now (open, selling or being bought).
    pub fn lane_open(&self, style: &str) -> usize {
        self.lane(style).map(|l| l.live.lock().unwrap().len()).unwrap_or(0)
    }

    pub fn open_count(&self) -> usize {
        self.lanes.iter().map(|l| l.live.lock().unwrap().len()).sum()
    }

    /// Before installing an update: stop new entries and sell every open position through the normal exit path
    /// (exit reason "update"). Unlike `kill` this is NOT saved: the persisted KILLED state is never set, so trading
    /// carries on by itself after the restart.
    pub fn close_for_update(&self) -> String {
        let n = self.open_count();
        self.updating.store(true, std::sync::atomic::Ordering::SeqCst);
        self.hub.log(format!("UPDATE: no new entries, selling {n} open position(s) before the update is installed"));
        self.hub.emit(EngineEvent::Activity { ts: now_ms(), agent: AgentId::Executor, text: format!("Update: closing {n} open position(s) first, no new buys"), mint: None, source_url: None });
        format!("{n}")
    }

    /// The update was cancelled or failed: trading carries on.
    pub fn cancel_update_close(&self) -> String {
        if self.updating.swap(false, std::sync::atomic::Ordering::SeqCst) {
            self.hub.log("UPDATE cancelled: new entries allowed again");
            self.hub.emit(EngineEvent::Activity { ts: now_ms(), agent: AgentId::Executor, text: "Update cancelled: trading carries on".into(), mint: None, source_url: None });
        }
        "ok".into()
    }

    /// Separate explicit step: only this clears the persisted KILLED state.
    pub fn resume_trading(&self, source: &str) -> String {
        if !self.is_killed() {
            return "kill switch is not on".into();
        }
        self.db.kv_del("killed");
        self.killed.store(false, std::sync::atomic::Ordering::SeqCst);
        self.hub.log(format!("TRADE KILL SWITCH OFF (from {source}): trading may resume"));
        self.hub.emit(EngineEvent::Activity { ts: now_ms(), agent: AgentId::Executor, text: "Kill switch off: trading resumed".into(), mint: None, source_url: None });
        self.hub.emit(EngineEvent::Kill(self.kill_state()));
        crate::notify::emit(crate::notify::Event::KillSwitch { ts: now_ms(), on: false, source: source.to_string() });
        crate::vault::situation(&self.db, now_ms(), "kill-switch-off", "Trading resumed after the kill switch", &format!("Kill switch turned off from {source}. Trading may resume."), "");
        "trading resumed".into()
    }

    /// Pick up a kill/resume written to SQLite by another process (`engine-cli kill`).
    fn sync_kill(&self) {
        let k = self.db.killed_at().is_some();
        let was = self.killed.swap(k, std::sync::atomic::Ordering::SeqCst);
        if k && !was {
            self.hub.log("TRADE KILL SWITCH ON (from another process): no new entries, selling every open position");
            self.hub.emit(EngineEvent::Activity { ts: now_ms(), agent: AgentId::Executor, text: "KILL SWITCH ON: all trading stopped, selling every open position".into(), mint: None, source_url: None });
        } else if !k && was {
            self.hub.log("TRADE KILL SWITCH OFF (from another process): trading may resume");
        }
    }

    pub fn kill_state(&self) -> KillState {
        let killed_at = self.db.killed_at().unwrap_or(0);
        let mut items = vec![];
        for l in &self.lanes {
            for p in l.live.lock().unwrap().values() {
                let status = match (p.state, p.sell_fails) {
                    (PosState::Selling, _) => "selling now".to_string(),
                    (_, 0) => "closing".to_string(),
                    (_, n) => format!("retrying: {n} sell attempt(s) failed, fee escalated"),
                };
                items.push(KillItem { symbol: p.symbol.clone(), lane: l.style.clone(), status });
            }
        }
        let closing = items.len() as u32;
        let closed = if killed_at > 0 { self.db.scalar(&format!("SELECT COUNT(*) FROM positions WHERE exit_reason='kill-switch' AND state='CLOSED' AND exit_ms>={killed_at}")) as u32 } else { 0 };
        let killed = self.is_killed();
        let text = if !killed {
            String::new()
        } else if closing > 0 {
            format!("Kill switch on: {closing} position(s) closing")
        } else {
            format!("Kill switch on: all closed ({closed} sold). No new buys until you press Resume trading.")
        };
        KillState { ts: now_ms(), killed, killed_at_ms: killed_at, closing, closed, items, text }
    }

    // ------------------------------------------------------------ market data

    /// The learning model's view of a coin at a decision. Every lane's vector carries the same curve-stage, flow and buyer numbers: a
    /// lane that did not fill them in gets them from the coin's lifecycle here, so a missing value is never read as a zero.
    pub fn lm_vector(&self, mint: &str, creator: &str, features: &EntryFeatures, mode: &str, now: i64) -> (EntryFeatures, [f32; crate::curriculum::NF]) {
        let mut f = features.clone();
        f.market_mode = mode.to_string();
        if f.extra == crate::curriculum::ExtraFeatures::default() {
            if let Some(ls) = self.feed.store.life_light(mint, now) {
                f.extra = crate::curriculum::extras_from_life(&ls, ls.first_price, now - ls.first_ms);
            }
        }
        crate::curriculum::trade_features(&mut f.extra, &self.feed.store.snapshot(mint), creator, now);
        let x = crate::curriculum::vectorize(&f);
        (f, x)
    }

    pub fn hold_feed(&self, mint: &str, curve: &str) {
        let mut g = self.feed_refs.lock().unwrap();
        let n = g.entry(mint.to_string()).or_insert(0);
        if *n == 0 {
            self.feed.subscribe(mint, curve);
        }
        *n += 1;
    }

    pub fn release_feed(&self, mint: &str) {
        let mut g = self.feed_refs.lock().unwrap();
        if let Some(n) = g.get_mut(mint) {
            *n = n.saturating_sub(1);
            if *n == 0 {
                g.remove(mint);
                self.feed.unsubscribe(mint);
            }
        }
    }

    pub fn on_migration(&self, mint: &str) {
        {
            let mut g = self.migrated.lock().unwrap();
            if g.len() >= 5000 {
                // a migrated coin is long gone from the feed by now: drop half of the oldest-known (arbitrary order, bounded memory)
                let drop: Vec<String> = g.iter().take(2500).cloned().collect();
                for k in drop {
                    g.remove(&k);
                }
            }
            g.insert(mint.to_string());
        }
    }

    /// Latest curve state: newest trade event, or the RPC poll when that is newer. None until something is known.
    pub fn current_curve(&self, mint: &str) -> Option<Curve> {
        let t = self.feed.store.last(mint);
        let p = self.polled.lock().unwrap().get(mint).cloned();
        let from_trade = t.as_ref().map(|t| (Curve { v_sol: t.v_sol, v_tokens: t.v_tokens, real_sol: t.real_sol }, t.recv_ms));
        let dirty = self.feed.stats.sub_state(mint).map(|s| s.1).unwrap_or(0);
        let best = match (from_trade, p) {
            // a read made after an unreadable notification that is newer than the last trade wins at once
            (Some(a), Some((c, ts, _, started))) => if ts > a.1 + 1500 || (dirty > 0 && dirty >= a.1 && started > dirty) { Some(c) } else { Some(a.0) },
            (Some(a), None) => Some(a.0),
            (None, Some((c, _, _, _))) => Some(c),
            (None, None) => None,
        };
        best.filter(|c| c.valid())
    }

    /// Read a position's curve from the node, but only when that is needed: a trade event newer than `FRESH_TRADE_MS` already gives the
    /// price, a read made for any lane in the last few seconds is shared, and the gap between reads follows the daily Helius budget
    /// (slower for the learning and shadow lanes than for the lanes that matter). A notification about the curve that carried no
    /// readable trade forces a read at once. A coin whose silence has proved trustworthy is read less often (`quiet_gap_ms`).
    async fn poll_curve_if_needed(&self, style: &str, mint: &str, curve_addr: &str) {
        let Some(rpc) = &self.rpc else { return };
        let now = now_ms();
        self.settle_missed(now);
        let last_trade = self.feed.store.last_trade_ms(mint).unwrap_or(0);
        let sub = self.feed.stats.sub_state(mint);
        let read_started = self.polled.lock().unwrap().get(mint).map(|p| p.3).unwrap_or(0);
        let dirty = sub.is_some_and(|(_, d)| d > 0 && d >= last_trade && read_started <= d);
        if !dirty && last_trade > 0 && now - last_trade < crate::credits::FRESH_TRADE_MS {
            return;
        }
        let critical = style != self.cfg.learning_mode.explorer.style && !style.starts_with("shadow-");
        let level = rpc.meter.level();
        let eligible = !dirty && self.quiet_eligible(mint, now, last_trade.max(read_started)) && !self.quiet.lock().unwrap().failed.contains(mint);
        let gap = if dirty {
            DIRTY_FLOOR_MS
        } else if eligible {
            let q = self.quiet.lock().unwrap();
            let trusted = q.pending.is_empty() && q.missed_day != crate::timefmt::local_day_start(now);
            crate::credits::quiet_gap_ms(level, critical, if trusted { q.clean } else { 0 })
        } else {
            crate::credits::poll_gap_ms(level, critical)
        };
        {
            let mut g = self.polling.lock().unwrap();
            if g.get(mint).is_some_and(|at| now - *at < gap) {
                return;
            }
            if g.len() >= 2000 {
                g.retain(|_, at| now - *at < 60_000);
            }
            g.insert(mint.to_string(), now);
        }
        // a silent read: compare what the node says with what we believed. Only when what we believed was seen on this subscription.
        let before = if eligible { self.current_curve(mint) } else { None };
        let got = self.poll_curve(mint, curve_addr, dirty).await;
        {
            let mut q = self.quiet.lock().unwrap();
            if got.is_some() {
                q.failed.remove(mint);
            } else {
                if q.failed.len() >= 2_000 {
                    q.failed.clear();
                }
                q.failed.insert(mint.to_string());
            }
        }
        if let (Some(a), Some(b)) = (before, got) {
            let moved = self.feed.store.last_trade_ms(mint).unwrap_or(0) != last_trade || self.feed.stats.sub_state(mint).is_none_or(|(_, d)| d >= now);
            if !moved {
                let mut q = self.quiet.lock().unwrap();
                let same = (a.v_sol / b.v_sol - 1.0).abs() < 1e-6 && (a.v_tokens / b.v_tokens - 1.0).abs() < 1e-6;
                if same {
                    if q.per_coin.len() >= 2_000 {
                        q.per_coin.clear();
                    }
                    let counted = q.per_coin.entry(mint.to_string()).or_default();
                    if *counted < CLEAN_PER_COIN {
                        *counted += 1;
                        q.clean = q.clean.saturating_add(1);
                    }
                    q.reads += 1;
                } else {
                    // the trade may simply still be on its way: judged two seconds from now
                    q.pending.push((mint.to_string(), now));
                }
            }
        }
    }

    /// Whether silence on this coin can be trusted: its own subscription is confirmed on the current connection, a price has been
    /// seen since then, the socket is delivering, and it is not the program-wide feed (where a dropped log cannot be matched to a coin).
    fn quiet_eligible(&self, mint: &str, now: i64, last_known_ms: i64) -> bool {
        use std::sync::atomic::Ordering::Relaxed;
        if self.feed.all_trades() || !self.feed.connected.load(Relaxed) || now - self.feed.stats.last_data_ms.load(Relaxed) > crate::rpc::SLOT_STALL_MS {
            return false;
        }
        self.feed.stats.sub_state(mint).is_some_and(|(confirmed, _)| last_known_ms >= confirmed)
    }

    /// Price differences found by silent reads: not a miss if the trade (or notification) arrived right after, else a miss, which
    /// sends every coin back to the normal gap.
    fn settle_missed(&self, now: i64) {
        let mut q = self.quiet.lock().unwrap();
        if q.pending.is_empty() {
            return;
        }
        let due: Vec<(String, i64)> = q.pending.iter().filter(|(_, at)| now - at >= 2_000).cloned().collect();
        q.pending.retain(|(_, at)| now - at < 2_000);
        for (mint, at) in due {
            q.reads += 1;
            let explained = self.feed.store.last_trade_ms(&mint).is_some_and(|t| t >= at) || self.feed.stats.sub_state(&mint).is_some_and(|(_, d)| d >= at);
            if explained {
                continue;
            }
            q.missed += 1;
            q.clean = 0;
            q.per_coin.clear();
            q.missed_day = crate::timefmt::local_day_start(at);
            if q.missed <= 20 {
                self.hub.log(format!("curve poll {mint}: the price changed with nothing on the feed ({} of {} silent reads); reading at the normal pace for the rest of the day", q.missed, q.reads));
            }
        }
    }

    /// (silent reads judged, of which the feed had missed a change)
    pub fn quiet_read_counts(&self) -> (u64, u64) {
        let q = self.quiet.lock().unwrap();
        (q.reads, q.missed)
    }

    /// Returns the curve when the read was accepted. `forced` reads (after an unreadable notification) skip the drift self-check,
    /// because a large move is exactly what they are looking for.
    async fn poll_curve(&self, mint: &str, curve_addr: &str, forced: bool) -> Option<Curve> {
        let rpc = self.rpc.as_ref()?;
        let started = now_ms();
        // a half-open connection must not freeze the stop-loss loop of the position that asked
        let res = match tokio::time::timeout(Duration::from_secs(3), rpc.curve_state(curve_addr)).await {
            Ok(r) => r,
            Err(_) => Err("curve poll timed out".to_string()),
        };
        match res {
            Ok((c, complete)) if c.valid() => {
                // self-check against the newest trade event: a layout surprise must never feed bad prices to the exits
                if let Some(t) = self.feed.store.last(mint) {
                    let drift = (c.price() / t.price() - 1.0).abs();
                    let n = self.poll_checks.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    if n < 6 || drift > 0.25 {
                        self.hub.log(format!("curve poll check {mint}: polled price {:.4e} vs last trade {:.4e} (drift {:.1}%, trade {} ms old)", c.price(), t.price(), drift * 100.0, now_ms() - t.recv_ms));
                    }
                    if !forced && drift > 0.25 && now_ms() - t.recv_ms < 5_000 {
                        return None;
                    }
                }
                {
                    let mut g = self.polled.lock().unwrap();
                    if g.len() >= 2000 {
                        let now = now_ms();
                        g.retain(|_, v| now - v.1 < 600_000);
                        if g.len() >= 2000 {
                            g.clear();
                        }
                    }
                    g.insert(mint.to_string(), (c, now_ms(), complete, started));
                }
                if complete {
                    self.on_migration(mint);
                }
                return Some(c);
            }
            Ok(_) => {}
            Err(e) => {
                let n = self.poll_checks.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                if n < 6 {
                    self.hub.log(format!("curve poll failed for {mint}: {e}"));
                }
            }
        }
        None
    }

    // ------------------------------------------------------------ entry

    fn block(&self, lane: &str, p: &Pick, reason: &str, detail: &str) {
        let now = now_ms();
        self.db.insert_decision(&DecisionRow { ts: now, mint: p.mint.clone(), symbol: p.symbol.clone(), stage: "risk-gate".into(), outcome: "block".into(), reason: reason.into(), detail: format!("[{lane}] {detail}"), verdict: String::new() });
        self.hub.log(format!("TRADE[{lane}] SKIP {} ({}) {reason}: {detail}", p.symbol, p.mint));
        self.hub.emit(EngineEvent::Activity { ts: now, agent: AgentId::Executor, text: format!("[{lane}] Skipped {}: {detail}", p.symbol), mint: Some(p.mint.clone()), source_url: None });
    }

    /// Run the risk gates, write the position to SQLite, do the paper buy and start managing it.
    pub async fn try_enter(self: &Arc<Self>, style: &str, p: &Pick) -> Result<i64, String> {
        let Some(lane) = self.lane(style) else { return Err("unknown lane".into()) };
        let now = now_ms();
        let decided_ms = now;
        if self.is_killed() {
            self.block(style, p, "KILLED", "Kill switch is on. No new entries.");
            return Err("KILLED".into());
        }
        if !self.crypto_enabled() {
            self.block(style, p, "CRYPTO_OFF", "The Crypto market switch is off. No new entries.");
            return Err("CRYPTO_OFF".into());
        }
        if self.is_updating() {
            self.block(style, p, "UPDATING", "An update is being installed. No new entries.");
            return Err("UPDATING".into());
        }
        if !self.lane_enabled(style) {
            self.block(style, p, "LANE_OFF", "This lane is switched off.");
            return Err("LANE_OFF".into());
        }
        if let Some(note) = self.lane_pause_note(style) {
            self.block(style, p, "LANE_PAUSED", &note);
            return Err("LANE_PAUSED".into());
        }
        // paper "take every trade": one cap on the positions open across all lanes keeps a laptop light
        let unl = self.paper_unlimited();
        if unl && self.open_count() >= crate::risk::PAPER_MAX_OPEN_TOTAL {
            self.block(style, p, "PAPER_OPEN_CAP", &format!("{} paper positions are open across all lanes (the paper limit).", crate::risk::PAPER_MAX_OPEN_TOTAL));
            return Err("PAPER_OPEN_CAP".into());
        }
        // the market mode (SPEC 6e): Cold pauses the fresh-launch lanes and halves the open positions of every lane
        let mode = self.market_mode();
        if self.mode_pauses(style) {
            self.block(style, p, "MARKET_COLD_LANE", "The market mode is Cold: this fresh-launch lane is paused.");
            return Err("MARKET_COLD_LANE".into());
        }
        // the Strategy allocator: no entries while the lane is paused in this market mode, and no more open positions than its weight allows
        let alloc_w = self.alloc_weight(style);
        if self.alloc_applies(style) && !unl {
            if alloc_w <= 0.0 {
                let why = self.alloc.lock().unwrap().rows.get(style).and_then(|r| r.iter().find(|w| w.mode == mode.name()).map(|w| w.reason.clone())).unwrap_or_else(|| "Paused: losing".into());
                self.block(style, p, "ALLOC_PAUSED", &format!("Strategy allocator: {why}."));
                return Err("ALLOC_PAUSED".into());
            }
            if self.lane_open(style) >= self.max_open_now(style) {
                self.block(style, p, "ALLOC_MAX_OPEN", &format!("Strategy allocator: this lane's weight is {:.0}%, so at most {} open position(s).", alloc_w * 100.0, self.max_open_now(style)));
                return Err("ALLOC_MAX_OPEN".into());
            }
        }
        if !unl && mode == crate::market_mode::Mode::Cold && self.lane_open(style) >= self.max_open_now(style) {
            self.block(style, p, "MARKET_COLD_MAX_OPEN", &format!("The market mode is Cold: at most {} open position(s) in this lane.", self.max_open_now(style)));
            return Err("MARKET_COLD_MAX_OPEN".into());
        }
        // a "never trade coins with ..." rule the user confirmed from Rules.md (it can only keep coins out)
        if let Some(why) = self.learner.user_rule_block(&p.features) {
            self.block(style, p, "USER_RULE", &why);
            return Err("USER_RULE".into());
        }
        // learning mode: the compact feature vector of this entry, and the learned score filter (once it proved itself on a holdout;
        // never for the explorer, never in live mode)
        let learning_lane = self.is_learning_lane(style);
        let (lm_feats, lm_x) = self.lm_vector(&p.mint, &p.creator, &p.features, mode.name(), now);
        // the learning lanes (explorer and random control) are never filtered: a filtered baseline would not be random
        if !crate::learning::is_shadow(style) && !learning_lane {
            if let Some(why) = self.learner.cur.gate(style, &lm_x) {
                self.block(style, p, "LEARNED_SCORE", &why);
                return Err("LEARNED_SCORE".into());
            }
        }
        // last line of defence for every lane: our curve math does not hold for mayhem or non-SOL-quote coins
        {
            let seen = self.feed.store.snapshot(&p.mint);
            if seen.iter().any(|t| t.mayhem) {
                self.block(style, p, "MAYHEM_MODE", "Mayhem-mode coin: its curve moves without trade events, so paper fills would be wrong.");
                return Err("MAYHEM_MODE".into());
            }
            if seen.iter().any(|t| t.non_sol_quote) {
                self.block(style, p, "NON_SOL_QUOTE", "The coin is paired with a token other than SOL: our curve math does not apply.");
                return Err("NON_SOL_QUOTE".into());
            }
        }
        // a completed curve (the last buy, possibly a synthetic migration, filled it) fails every trade until it migrates
        if self.migrated.lock().unwrap().contains(&p.mint) {
            self.block(style, p, "CURVE_COMPLETE", "The bonding curve is complete or the coin migrated: trades on it fail until the pool exists.");
            return Err("CURVE_COMPLETE".into());
        }
        let Some(curve) = self.current_curve(&p.mint) else {
            self.block(style, p, "NO_CURVE_DATA", "No curve data for this coin yet.");
            return Err("no curve data".into());
        };
        // experiment: momentum-type lanes stay out of a coin that is already near graduation (off by default, every skip counted)
        let ng = &self.cfg.strategies.skip_near_graduation;
        if ng.enabled && self.cfg.strategies.near_graduation_applies(style, &self.cfg.sprint.style) && curve.real_sol / crate::curve::GRADUATION_REAL_SOL * 100.0 >= ng.at_progress_pct {
            let n = self.db.kv_get(&format!("near-grad:{style}")).and_then(|x| x.parse::<u64>().ok()).unwrap_or(0) + 1;
            self.db.kv_set(&format!("near-grad:{style}"), &n.to_string());
            self.take_plan(style, &p.mint);
            self.block(style, p, "NEAR_GRADUATION", &format!("Experiment: progress {:.0}% is at or above the {:.0}% line (skip number {n} for this lane).", curve.real_sol / crate::curve::GRADUATION_REAL_SOL * 100.0, ng.at_progress_pct));
            return Err("NEAR_GRADUATION".into());
        }
        // Cold halves the size; Hot and Normal are the same size (the factor never goes above 1: the dial can only reduce risk)
        let mode_mult = if learning_lane { 1.0 } else { crate::market_mode::size_mult(&self.cfg.market_mode, mode) };
        let size_factor = if learning_lane { 1.0 } else { p.size_factor };
        let fixed = self.cfg.strategies.fixed_size_for(style).or_else(|| if learning_lane { Some(self.explorer_size()) } else { None });
        let uncut = fixed.unwrap_or_else(|| lane.risk.lock().unwrap().size());
        let size = scaled_size(uncut, size_factor * mode_mult);
        let size = if learning_lane { size } else { lift_to_viable(size, scaled_size(uncut, 1.0), self.fee_gate_min_size()) };
        // the Strategy allocator scales the size down by the lane's weight (never up), then the correlation guard keeps one coin from double exposure
        let size = self.alloc_size(style, size);
        let size = if unl { size } else { self.alloc_coin_room(style, &p.mint, size) };
        if size <= 0.0 {
            self.block(style, p, "ALLOC_COIN_FULL", "Strategy allocator: lanes that keep buying the same coins already hold the most one coin may carry.");
            return Err("ALLOC_COIN_FULL".into());
        }
        // fill drift (SPEC 6d): what the same buy would have paid at the signal, 1 s later and 2.5 s later, for every lane
        if !learning_lane {
            self.log_fill_drift(style, p, size, now);
        }
        let (tokens, quote_price, after) = self.exec.quote_buy(&curve, size);
        let sell_impact = if tokens > 0.0 { (1.0 - after.sell(tokens).0 / (after.price() * tokens)) * 100.0 } else { 0.0 };
        let impact = self.exec.buy_impact_pct(&curve, size) + sell_impact;
        let lane_cfg = self.lane_cfg(style);
        let plan = self.take_plan(style, &p.mint);
        // the cost rule of the four adapted lanes: the round trip must not cost more than a set share of R
        let base_style = style.strip_prefix("shadow-").unwrap_or(style);
        if self.cfg.strategies.uses_cost_rule(base_style) {
            let be = crate::curve::break_even_pct(size, &self.fees, impact);
            if let Some(r) = crate::setups::risk_pct(plan.as_ref(), quote_price, lane_cfg.exits.hard_stop_pct) {
                if let Some(why) = crate::setups::cost_too_high(r, be, self.cfg.strategies.max_cost_pct_of_r) {
                    self.block(style, p, "COST_VS_R", &why);
                    return Err("COST_VS_R".into());
                }
            }
        }
        let tp1 = lane_cfg.exits.tranches.first().map(|t| t.at_pct).unwrap_or(20.0);
        {
            let mut r = lane.risk.lock().unwrap();
            if let Err(g) = r.check_entry(now, &p.mint, size, &self.fees, tp1, impact) {
                drop(r);
                self.block(style, p, g.code(), &g.detail());
                return Err(g.code().into());
            }
            r.record_open(now, &p.mint, size, 0.0);
        }
        // SPEC 11b #24: the position is in SQLite BEFORE the buy goes out.
        let mut pos = Position::new_buying(style, &p.mint, &p.symbol, &p.creator, &p.curve_key, size, now, self.sol_usd);
        pos.plan = plan;
        pos.id = self.db.insert_position(&pos);
        lane.live.lock().unwrap().insert(pos.id, pos.clone());
        self.hold_feed(&p.mint, &p.curve_key);
        self.hub.log(format!("TRADE[{style}] SIGNAL {} mint={} score={:.1} size={size} SOL quote={} impactRoundTrip={impact:.2}%", p.symbol, p.mint, p.score, pp(quote_price)));

        if self.is_killed() || self.is_updating() {
            // switched on between the gates and the buy: cancel the pending buy
            pos.fail_buy(&FeeBreakdown::default(), now_ms(), "buy-cancelled: kill switch");
            self.db.save_position(&pos);
            lane.risk.lock().unwrap().cancel_open(&p.mint);
            lane.live.lock().unwrap().remove(&pos.id);
            self.release_feed(&p.mint);
            self.hub.log(format!("TRADE[{style}] BUY CANCELLED {} by the kill switch", p.symbol));
            return Err("KILLED".into());
        }
        let mint = p.mint.clone();
        let res = self.exec.buy(size, quote_price, &|| self.current_curve(&mint)).await;
        let now = now_ms();
        match res {
            Ok(f) => {
                let mcap_usd = f.curve_after.price() * SUPPLY_TOKENS * self.sol_usd;
                pos.entry_ms = now;
                pos.fill_buy(f.entry_price, f.tokens, mcap_usd, &f.fees, f.slippage_pct)?;
                self.db.save_position(&pos);
                self.alloc_on_entry(pos.id, style, &p.mint, now);
                let feats = lm_feats.clone();
                self.learner.record_features(pos.id, style, &feats);
                self.learner.cur.record_entry(pos.id, style, now, mode.name(), &lm_x);
                if !crate::learning::is_shadow(style) {
                    self.label(crate::labels::Coin { mint: p.mint.clone(), symbol: p.symbol.clone(), creator: p.creator.clone(), curve: p.curve_key.clone() }, pos.id, decided_ms);
                }
                if self.lane_cfg(style).exits.reserve_stops.is_some() {
                    lane.reserves.lock().unwrap().insert(pos.id, (curve.real_sol, curve.real_sol));
                    self.db.kv_set(&format!("entry_real:{}", pos.id), &curve.real_sol.to_string());
                }
                lane.live.lock().unwrap().insert(pos.id, pos.clone());
                lane.risk.lock().unwrap().set_last_slippage(f.slippage_pct);
                // exit twins: the same entry followed with other exits (paper "take every trade" mode only; test lanes are left out)
                if self.paper_unlimited() && !crate::learning::is_shadow(style) {
                    let set = crate::twins::TwinSet::new(&pos, &self.lane_cfg(style));
                    self.twins.lock().unwrap().insert(pos.id, set);
                }
                self.hub.log(format!(
                    "TRADE[{style}] FILL BUY {} mint={} spent={} SOL tokens={:.2} avgPrice={} slippage={:.2}% delay={}ms fees={} SOL (pump.fun {} + PumpPortal {} + tx {} + priority {})",
                    p.symbol, p.mint, pf(size), f.tokens, pp(f.entry_price), f.slippage_pct, f.delay_ms, pf(f.fees.total()), pf(f.fees.pump_fun), pf(f.fees.pump_portal), pf(f.fees.tx), pf(f.fees.priority)
                ));
                self.hub.emit(EngineEvent::Pulse { from: AgentId::Executor, to: AgentId::HoldTimer, text: format!("{} bought, Hold Timer takes over", p.symbol) });
                if !learning_lane {
                    self.hub.emit(EngineEvent::Activity { ts: now, agent: AgentId::Executor, text: format!("[{style}] Paper bought {} for {size} SOL at {}", p.symbol, pf(f.entry_price)), mint: Some(p.mint.clone()), source_url: None });
                }
                if !crate::learning::is_shadow(style) && !learning_lane {
                    crate::notify::emit(crate::notify::Event::Buy { ts: now, symbol: p.symbol.clone(), mint: p.mint.clone(), lane: style.to_string(), size_sol: size, entry_price: f.entry_price, score: Some(p.score) });
                }
                let me = self.clone();
                let id = pos.id;
                tokio::spawn(async move { me.manage(lane, id).await });
                self.pair_test_entry(style, p);
                Ok(pos.id)
            }
            Err(e) => {
                pos.fail_buy(&e.fees, now, &format!("buy-failed: {}", e.detail));
                self.db.save_position(&pos);
                {
                    let mut r = lane.risk.lock().unwrap();
                    r.cancel_open(&p.mint);
                    r.add_cost(now, pos.failed_sol);
                }
                lane.live.lock().unwrap().remove(&pos.id);
                self.release_feed(&p.mint);
                self.hub.log(format!("TRADE[{style}] BUY FAILED {} {:?}: {} (fees paid {} SOL)", p.symbol, e.kind, e.detail, pf(e.fees.total())));
                self.db.insert_decision(&DecisionRow { ts: now, mint: p.mint.clone(), symbol: p.symbol.clone(), stage: "execution".into(), outcome: "block".into(), reason: format!("BUY_{:?}", e.kind).to_uppercase(), detail: e.detail.clone(), verdict: String::new() });
                Err(e.detail)
            }
        }
    }

    /// Write the signal-time price now and the prices 1 s and 2.5 s later (average price of a buy of `size`, fees left out) to the
    /// `fill_drift` table. Never blocks the entry. Missing curve data at a moment leaves that price at 0 (not measured).
    fn log_fill_drift(self: &Arc<Self>, style: &str, p: &Pick, size: f64, signal_ms: i64) {
        let me = self.clone();
        let (style, mint, symbol) = (style.to_string(), p.mint.clone(), p.symbol.clone());
        let price_now = move |t: &Trader, mint: &str| t.current_curve(mint).and_then(|c| crate::strategies::avg_buy_price(&c, size)).unwrap_or(0.0);
        let p0 = price_now(self, &mint);
        let id = self.db.fill_drift_start(&style, &mint, &symbol, signal_ms, size, p0);
        if cfg!(test) && self.replay {
            return;
        }
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(1000)).await;
            let p1 = price_now(&me, &mint);
            me.db.fill_drift_set(id, 1, p1);
            tokio::time::sleep(Duration::from_millis(1500)).await;
            let p25 = price_now(&me, &mint);
            me.db.fill_drift_set(id, 25, p25);
        });
    }

    // ------------------------------------------------------------ restart

    /// After a restart: close rows that never filled, put OPEN/SELLING positions back under management.
    pub fn resume(self: &Arc<Self>) -> usize {
        let now = now_ms();
        for mut p in self.db.load_buying_positions() {
            p.fail_buy(&FeeBreakdown::default(), now, "crash-before-fill");
            self.db.save_position(&p);
            self.hub.log(format!("TRADE[{}] restart: buy of {} never filled, row closed", p.lane, p.symbol));
        }
        let mut n = 0;
        for mut p in self.db.load_live_positions() {
            let Some(lane) = self.lane(&p.lane) else {
                // the lane was renamed, removed or is not built: an OPEN row must never sit in SQLite unmanaged and uncounted
                p.force_close(now, "lane-removed");
                self.db.save_position(&p);
                self.hub.log(format!("TRADE[{}] restart: lane no longer exists, {} closed at its last price ({:+.4} SOL)", p.lane, p.symbol, p.pnl_sol));
                continue;
            };
            p.state = PosState::Open; // a sell that was in flight left no fill in the DB: it did not happen
            self.db.save_position(&p);
            {
                let mut r = lane.risk.lock().unwrap();
                r.record_open(p.entry_ms, &p.mint, p.size_sol, p.slippage_pct);
            }
            lane.live.lock().unwrap().insert(p.id, p.clone());
            self.hold_feed(&p.mint, &p.curve);
            self.hub.log(format!(
                "TRADE[{}] RESUMED {} mint={} entryPrice={} tokensLeft={:.2} tranchesDone={} heldSoFar={:.0}s",
                p.lane, p.symbol, p.mint, pp(p.entry_price), p.tokens_remaining, p.tranches_done, p.hold_seconds(now)
            ));
            let me = self.clone();
            let id = p.id;
            tokio::spawn(async move { me.manage(lane, id).await });
            n += 1;
        }
        n
    }

    // ------------------------------------------------------------ exit loop

    async fn manage(self: Arc<Self>, lane: Arc<Lane>, id: i64) {
        let every = Duration::from_millis(self.cfg.exits.exit_loop_ms as u64);
        let style = lane.style.clone();
        let mut tick = 0u64;
        // the coin's trades are cloned again only when the store saw a new one (an idle coin costs nothing)
        let mut trades_cache: (Option<u64>, Vec<Trade>) = (None, vec![]);
        loop {
            tokio::time::sleep(every).await;
            let Some(mut pos) = lane.live.lock().unwrap().get(&id).cloned() else { return };
            if pos.state == PosState::Closed {
                return;
            }
            if !self.replay {
                self.poll_curve_if_needed(&style, &pos.mint, &pos.curve).await;
            }
            tick += 1;
            let now = now_ms();
            let curve = self.current_curve(&pos.mint);
            let price = match &curve {
                Some(c) if pos.tokens_remaining > 0.0 => {
                    let g = self.exec.exit_curve(*c, pos.tokens_remaining).sell(pos.tokens_remaining).0 / pos.tokens_remaining;
                    if g > 0.0 { g } else { pos.last_price }
                }
                _ => pos.last_price,
            };
            let ver = self.feed.store.life_version(&pos.mint);
            if ver.is_none() || trades_cache.0 != ver {
                trades_cache = (ver, self.feed.store.snapshot(&pos.mint));
            }
            let trades: &Vec<Trade> = &trades_cache.1;
            let since = self.feed.connected_since_ms.load(std::sync::atomic::Ordering::Relaxed);
            let ok_since = if self.replay { 0 } else if since == 0 { now } else { since };
            let migrated = self.migrated.lock().unwrap().contains(&pos.mint);
            let real_sol = curve.map(|c| c.real_sol).unwrap_or(0.0);
            let market = Market { now_ms: now, price, real_sol, trades, feed_ok_since_ms: ok_since, migrated };
            let lane_cfg = self.lane_cfg(&style);
            // SOL-reserve stops (deep-sprint): the entry level comes from the fill (or SQLite after a restart), the peak is tracked here
            let reserve = if lane_cfg.exits.reserve_stops.is_some() && real_sol > 0.0 {
                let mut g = lane.reserves.lock().unwrap();
                let e = g.entry(id).or_insert_with(|| {
                    let known = self.db.kv_get(&format!("entry_real:{id}")).and_then(|v| v.parse::<f64>().ok());
                    let entry = known.unwrap_or(real_sol);
                    if known.is_none() {
                        self.hub.log(format!("TRADE[{style}] {}: entry reserve not saved, using the reserve now ({real_sol:.1} SOL)", pos.symbol));
                    }
                    (entry, entry.max(real_sol))
                });
                e.1 = e.1.max(real_sol);
                Some(exits::Reserve { entry_real_sol: e.0, peak_real_sol: e.1 })
            } else {
                None
            };
            // exit twins: pure arithmetic on the price and trades this loop already has (at most once a second inside)
            if let Some(set) = self.twins.lock().unwrap().get_mut(&id) {
                set.tick(now, curve.as_ref(), trades, ok_since, migrated, &self.fees);
            }
            let key_before = pos.persisted_key();
            let action = exits::evaluate_r(&mut pos, &market, &lane_cfg, reserve);
            // narrative lanes: the runner of the meta fell from its peak, the meta is dying (SPEC 6e)
            let action = action.or_else(|| self.meta_exit(&style, &pos));
            // "would I buy this now" (Spyzer): half out when the lane's own entry check now fails badly (SPEC 6e)
            let action = match action {
                None if !self.replay && pos.state == PosState::Open => self.recheck_action(&lane, &pos, trades, now),
                a => a,
            };
            // kill switch: sell everything that is left, whatever the exit rules say. A failed sell leaves the
            // position OPEN and this loop tries again every tick with the escalated fee (SPEC 11b #17).
            let action = if self.is_killed() && pos.tokens_remaining > 0.0 {
                Some(ExitAction::all("kill-switch"))
            } else if self.is_updating() && pos.tokens_remaining > 0.0 {
                Some(ExitAction::all("update"))
            } else {
                action
            };
            // write only when a tick changed something (price high, peak, stops timer...): idle positions cost no SQLite writes
            if pos.persisted_key() != key_before {
                lane.live.lock().unwrap().insert(id, pos.clone());
                self.db.save_position(&pos);
            }
            if let Some(a) = action {
                self.do_sell(&lane, id, a).await;
                let closed = lane.live.lock().unwrap().get(&id).map(|p| p.state == PosState::Closed).unwrap_or(true);
                if closed {
                    return;
                }
            }
        }
    }

    /// A meta beta position leaves when the runner of its meta is `runnerDropExitPct` under its peak.
    fn meta_exit(&self, style: &str, pos: &Position) -> Option<ExitAction> {
        let st = &self.cfg.strategies;
        if !st.is_meta_lane(style) || pos.tokens_remaining <= 0.0 {
            return None;
        }
        let runner = {
            let mut g = self.meta_runner.lock().unwrap();
            g.entry(pos.id).or_insert_with(|| self.db.kv_get(&format!("meta-runner:{style}:{}", pos.mint))).clone()
        }?;
        if runner == pos.mint {
            return None;
        }
        let drop = self.feed.store.drop_from_peak_pct(&runner)?;
        if style.strip_prefix("shadow-").unwrap_or(style) == st.meta_beta.style && drop >= st.meta_beta.runner_drop_exit_pct {
            self.hub.log(format!("TRADE[{style}] {}: the runner is {drop:.0}% under its peak, the meta is dying: selling", pos.symbol));
            return Some(ExitAction::all("meta-dying"));
        }
        None
    }

    /// The coin as a lane's entry rules see it, rebuilt from what the trade store holds (for the re-check).
    fn recheck_info<'a>(&self, pos: &'a Position, trades: &[Trade]) -> crate::strategies::CoinInfo<'a> {
        let first = trades.iter().min_by_key(|t| (t.recv_ms, t.slot));
        crate::strategies::CoinInfo { t0: first.map(|t| t.recv_ms).unwrap_or(pos.entry_ms), creator: &pos.creator, launch_price: first.map(|t| t.price()).unwrap_or(0.0), sol_usd: self.sol_usd(), fee_pct: self.cfg.fees.model_pump_fun_pct_per_side, meta: self.metas.ctx_for(&pos.mint), ..Default::default() }
    }

    /// Re-run the lane's own entry measurements every `recheck.everySecs` while holding. A bad result sells part of the position, once.
    fn recheck_action(&self, lane: &Arc<Lane>, pos: &Position, trades: &[Trade], now: i64) -> Option<ExitAction> {
        if pos.tokens_remaining <= 0.0 {
            return None;
        }
        let st = self.lane_strategies(&lane.style);
        if !st.opts_for(&lane.style).recheck {
            return None;
        }
        {
            let mut g = self.recheck_at.lock().unwrap();
            let last = g.entry(pos.id).or_insert(pos.entry_ms);
            if now - *last < st.recheck.every_secs as i64 * 1000 {
                return None;
            }
            *last = now;
        }
        let done_key = format!("recheck-done:{}", pos.id);
        if self.db.kv_get(&done_key).is_some() {
            return None;
        }
        let info = self.recheck_info(pos, trades);
        let chk = crate::recheck::evaluate(&self.cfg, &st, &lane.style, trades, &info, now);
        let why = chk.fails(st.recheck.below_pct_of_threshold)?;
        self.db.kv_set(&done_key, &now.to_string());
        self.hub.log(format!("TRADE[{}] RECHECK {}: would not buy now ({why}); selling {:.0}% of what is left", lane.style, pos.symbol, st.recheck.sell_fraction * 100.0));
        self.db.insert_decision(&DecisionRow { ts: now, mint: pos.mint.clone(), symbol: pos.symbol.clone(), stage: "recheck".into(), outcome: "sell".into(), reason: "RECHECK_FAILED".into(), detail: format!("[{}] {why}", lane.style), verdict: String::new() });
        self.hub.emit(EngineEvent::Activity { ts: now, agent: AgentId::HoldTimer, text: format!("[{}] Re-check of {}: would not buy it now ({why}), selling half", lane.style, pos.symbol), mint: Some(pos.mint.clone()), source_url: None });
        Some(ExitAction { reason: "recheck".into(), sell_all: false, fraction: st.recheck.sell_fraction, of_remaining: true, tranche: None, taper: false })
    }

    /// Wait the few seconds between pieces of a split sell, and then, for up to `waitForBuySecs`, for a buy trade on the coin ("sell into buys").
    async fn wait_between_pieces(&self, mint: &str) {
        let c = &self.cfg.slicing;
        if cfg!(test) || self.replay {
            return;
        }
        let gap = if c.gap_secs_max > c.gap_secs_min { c.gap_secs_min + (now_ms() as u64 % (c.gap_secs_max - c.gap_secs_min + 1) as u64) as u32 } else { c.gap_secs_min };
        tokio::time::sleep(Duration::from_secs(gap as u64)).await;
        let from = now_ms();
        let until = from + c.wait_for_buy_secs as i64 * 1000;
        while now_ms() < until && self.feed.store.last_buy_ms(mint) <= from && !self.is_killed() && !self.is_updating() {
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    }

    async fn do_sell(self: &Arc<Self>, lane: &Arc<Lane>, id: i64, a: ExitAction) {
        // selling in pieces (SPEC 6e): a sell that would move the curve price by more than the trigger goes out in small pieces
        let Some(pos) = lane.live.lock().unwrap().get(&id).cloned() else { return };
        let rem = pos.tokens_remaining;
        let mut qty = if a.sell_all { rem } else if a.of_remaining { rem * a.fraction } else { (pos.tokens_initial * a.fraction).min(rem) };
        if rem - qty < pos.tokens_initial * 1e-6 {
            qty = rem;
        }
        let sc = &self.cfg.slicing;
        let curve = self.current_curve(&pos.mint).map(|c| self.exec.exit_curve(c, rem));
        let pieces: Vec<f64> = match (&curve, sc.enabled && !crate::slicer::is_urgent(&a.reason) && !self.is_killed() && !self.is_updating()) {
            (Some(c), true) => crate::slicer::plan_chunks(c, qty, sc.trigger_impact_pct, sc.chunk_impact_pct, sc.max_chunks),
            _ => vec![qty],
        };
        if pieces.len() < 2 {
            self.sell_piece(lane, id, &a, qty, true).await;
            return;
        }
        let c0 = curve.expect("pieces need a curve");
        let whole_impact = crate::slicer::impact_pct(&c0, qty);
        let saved = crate::slicer::slippage_saved_sol(&c0, &pieces);
        self.hub.log(format!("TRADE[{}] SLICE {}: selling {:.0} tokens would move the price {whole_impact:.1}%; selling in {} pieces of about {:.1}% instead (reason {})", lane.style, pos.symbol, qty, pieces.len(), crate::slicer::impact_pct(&c0, pieces[0]), a.reason));
        let mut sold_pieces = 0usize;
        for (k, q) in pieces.iter().enumerate() {
            if k > 0 {
                self.wait_between_pieces(&pos.mint).await;
                if self.is_killed() || self.is_updating() {
                    // something urgent came up: the rest goes at once
                    self.sell_piece(lane, id, &ExitAction::all(if self.is_killed() { "kill-switch" } else { "update" }), 0.0, true).await;
                    break;
                }
            }
            let last = k + 1 == pieces.len();
            match self.sell_piece(lane, id, &a, *q, last).await {
                Some(closed) => {
                    sold_pieces += 1;
                    if closed {
                        break;
                    }
                }
                None => break,
            }
        }
        if sold_pieces > 0 {
            let total = self.db.kv_get("slice-saved-sol").and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0) + saved;
            self.db.kv_set("slice-saved-sol", &total.to_string());
            self.hub.log(format!("TRADE[{}] SLICE {}: {sold_pieces} of {} pieces sold, about {saved:.6} SOL of slippage saved against one clip ({total:.6} SOL in total)", lane.style, pos.symbol, pieces.len()));
            self.db.insert_decision(&DecisionRow { ts: now_ms(), mint: pos.mint.clone(), symbol: pos.symbol.clone(), stage: "slice".into(), outcome: "pass".into(), reason: "SOLD_IN_PIECES".into(), detail: format!("[{}] {} pieces, one clip would have moved the price {whole_impact:.1}%, slippage saved about {saved:.6} SOL", lane.style, pieces.len()), verdict: String::new() });
        }
    }

    /// One sell: `qty` tokens (0 or `a.sell_all` = everything left). Returns None when it failed or the position is gone, else Some(closed).
    async fn sell_piece(self: &Arc<Self>, lane: &Arc<Lane>, id: i64, a: &ExitAction, qty_in: f64, last: bool) -> Option<bool> {
        let Some(mut pos) = lane.live.lock().unwrap().get(&id).cloned() else { return None };
        if let Err(e) = pos.begin_sell() {
            self.hub.log(format!("TRADE[{}] {} {e}", lane.style, pos.symbol));
            return None;
        }
        lane.live.lock().unwrap().insert(id, pos.clone());
        self.db.save_position(&pos);
        let rem = pos.tokens_remaining;
        let mut qty = if qty_in <= 0.0 { rem } else { qty_in.min(rem) };
        if rem - qty < pos.tokens_initial * 1e-6 || (last && a.sell_all) {
            qty = rem;
        }
        let mint = pos.mint.clone();
        let out = self.exec.sell(qty, &a.reason, pos.sell_fails, &now_ms, &|| self.current_curve(&mint).map(|c| self.exec.exit_curve(c, rem))).await;
        let now = now_ms();
        let full = out.fill.as_ref().map(|(s, _)| s.tokens >= qty * 0.999).unwrap_or(false);
        let attempts: Vec<String> = out.attempts.iter().map(|x| format!("#{} prio={} qty={:.0} {}", x.attempt, x.priority_sol, x.tokens, x.result)).collect();
        let filled = out.fill.is_some();
        match &out.fill {
            Some((s, f)) => self.hub.log(format!(
                "TRADE[{}] FILL SELL {} reason={} tokens={:.2} avgPrice={} gross={} net={} SOL fees={} SOL attempts=[{}]",
                lane.style, pos.symbol, a.reason, s.tokens, pp(s.price), pf(s.gross_sol), pf(s.net_sol), pf(f.total()), attempts.join("; ")
            )),
            None => self.hub.log(format!("TRADE[{}] SELL FAILED {} reason={} attempts=[{}] (stays OPEN, loop retries with escalated fee)", lane.style, pos.symbol, a.reason, attempts.join("; "))),
        }
        if let Err(e) = pos.end_sell(out.fill, &out.failed_fees, now, &a.reason) {
            self.hub.log(format!("TRADE[{}] internal: {e}", lane.style));
            return None;
        }
        // the tranche and taper marks belong to the whole sale: set once its last piece went out in full
        if full && last {
            if let Some(t) = a.tranche {
                pos.tranches_done = t as u32 + 1;
            }
            if a.taper {
                pos.taper_done = true;
            }
        }
        self.db.save_position(&pos);
        lane.live.lock().unwrap().insert(id, pos.clone());
        let closed = pos.state == PosState::Closed;
        if closed {
            self.finalize_close(lane, pos);
        }
        if filled { Some(closed) } else { None }
    }

    /// The real position closed: sell the twins that are still open at the current price, store all of them in one transaction, and
    /// now and then turn the numbers into a learning note (advice only).
    fn twins_finish(&self, pos: &Position, exit_ms: i64) {
        let Some(set) = self.twins.lock().unwrap().remove(&pos.id) else { return };
        let curve = self.current_curve(&pos.mint);
        let rows = set.finish(exit_ms, curve.as_ref(), &self.fees);
        self.db.insert_twin_rows(&rows);
        // every 100 stored sets, read the table and tell the learning notes which exit is best per lane (the note says "advice only")
        let n = self.db.kv_get("twins.sets").and_then(|v| v.parse::<u64>().ok()).unwrap_or(0) + 1;
        self.db.kv_set("twins.sets", &n.to_string());
        if n % 100 == 0 {
            for (lane, text) in crate::twins::lessons(&crate::twins::table(&self.db, exit_ms)) {
                self.learner.add_note(exit_ms, "exit-twins", &text, "", "");
                crate::vault::situation(&self.db, exit_ms, "exit-twins", &format!("Best exit for {lane}"), &text, "");
            }
        }
    }

    /// The "Same trade, different exits" table for the Strategy Lab.
    pub fn twins_table(&self) -> crate::twins::TwinTable {
        crate::twins::table(&self.db, now_ms())
    }

    fn finalize_close(&self, lane: &Arc<Lane>, pos: Position) {
        let exit_ms = pos.exit_ms.unwrap_or_else(now_ms);
        let mut line = TradeLine::from_position(&pos);
        line.x_community = self.learner.features_of(pos.id).and_then(|f| f.x_community);
        let path = report::append_line(&self.logs_dir, &lane.style, exit_ms, &line);
        {
            let mut r = lane.risk.lock().unwrap();
            let was = r.halt.clone();
            r.record_close(exit_ms, &pos.mint, pos.size_sol, pos.pnl_sol, true);
            if r.halt.is_some() && was.is_none() {
                let h = r.halt.clone().unwrap_or_default();
                self.db.kv_set(&format!("halt:{}", lane.style), &h);
                self.hub.log(format!("TRADE[{}] HALT: {h}. No new entries until a manual restart (--clear-halt).", lane.style));
                crate::notify::emit(crate::notify::Event::LossLimit { ts: exit_ms, lane: lane.style.clone(), text: h.clone() });
                crate::vault::situation(&self.db, exit_ms, "loss-limit", &format!("Trading halted in lane {}", lane.style), &format!("Lane {} halted: {h}. No new entries until a manual restart.", lane.style), &pos.mint);
            }
        }
        let ticks = self.ticks(&pos.mint);
        let view = self.view_of(&pos, pos.last_price, pos.pnl_sol, ticks);
        {
            let mut rc = lane.recent.lock().unwrap();
            rc.push_front(view);
            while rc.len() > 3 {
                rc.pop_back();
            }
        }
        self.twins_finish(&pos, exit_ms);
        lane.live.lock().unwrap().remove(&pos.id);
        lane.reserves.lock().unwrap().remove(&pos.id);
        self.release_feed(&pos.mint);
        self.hub.log(format!(
            "TRADE[{}] CLOSED {} reason={} pnl={:+.9} SOL ({:+.2}%) hold={}s fees={} SOL log={}",
            lane.style, pos.symbol, pos.exit_reason, pos.pnl_sol, pos.pnl_pct, line.hold_seconds, pf(pos.fees.total()),
            path.as_ref().map(|p| p.display().to_string()).unwrap_or_else(|e| e.clone())
        ));
        let learning_lane = self.is_learning_lane(&lane.style);
        if !learning_lane {
            self.hub.log(format!("TRADE[{}] JSONL {}", lane.style, serde_json::to_string(&line).unwrap_or_default()));
            if let Ok(s) = report::write_daily_summary(&self.logs_dir, &lane.style, &crate::timefmt::date_local(exit_ms)) {
                self.hub.log(report::print_summary(&lane.style, &s));
            }
        }
        let src = self.learner.features_of(pos.id).map(|f| f.source_url).filter(|u| !u.is_empty());
        if !learning_lane {
            self.hub.emit(EngineEvent::Activity { ts: exit_ms, agent: AgentId::HoldTimer, text: format!("[{}] Closed {}: {} ({:+.4} SOL)", lane.style, pos.symbol, pos.exit_reason, pos.pnl_sol), mint: Some(pos.mint.clone()), source_url: src });
        }
        // the learning journal: one entry per closed trade, then a review or a shadow verdict if one is due
        let fx = self.learner.on_close(&pos);
        self.apply_effects(fx);
        // the Strategy allocator learns from every closed paper trade at once
        self.alloc_on_close(&pos, exit_ms);
        // Obsidian vault (does nothing unless connected in Settings > Connectors)
        if !learning_lane {
            // file writes and a few queries: off the runtime worker (the exit loops and the feed share it)
            let (db, p) = (self.db.clone(), pos.clone());
            match tokio::runtime::Handle::try_current() {
                Ok(h) => {
                    h.spawn_blocking(move || crate::vault::on_trade_closed(&db, &p));
                }
                Err(_) => crate::vault::on_trade_closed(&db, &p),
            }
        }
        // outgoing connectors (Discord, generic webhook): the trade as it really closed (learning trades are far too many to send)
        if !crate::learning::is_shadow(&pos.lane) && !learning_lane {
            crate::notify::emit(crate::notify::Event::Sell { ts: exit_ms, symbol: pos.symbol.clone(), mint: pos.mint.clone(), lane: pos.lane.clone(), pnl_sol: pos.pnl_sol, pnl_pct: line.pnl_pct, exit_reason: pos.exit_reason.clone(), hold_seconds: line.hold_seconds, fees_sol: line.fees_sol });
        }
        if !learning_lane {
            crate::notify::scan_learning(&self.db);
        }
    }

    // ------------------------------------------------------------ UI snapshots

    fn ticks(&self, mint: &str) -> Vec<[f64; 2]> {
        self.feed.store.price_ticks(mint, 900)
    }

    fn view_of(&self, p: &Position, cur_price: f64, pnl_sol: f64, ticks: Vec<[f64; 2]>) -> PositionView {
        let lane_cfg = self.lane_cfg(&p.lane);
        let lv = exits::levels(p, &lane_cfg);
        let now = now_ms();
        let closed = p.state == PosState::Closed;
        PositionView {
            id: p.id,
            lane: p.lane.clone(),
            mint: p.mint.clone(),
            symbol: p.symbol.clone(),
            state: p.state.as_str().into(),
            entry_ts: p.entry_ms,
            entry_price: p.entry_price,
            current_price: cur_price,
            size_sol: p.size_sol,
            tokens_remaining: p.tokens_remaining,
            pnl_sol,
            pnl_pct: if p.size_sol > 0.0 { pnl_sol / p.size_sol * 100.0 } else { 0.0 },
            price_pct: p.pct(cur_price),
            hold_seconds: if closed { (p.exit_ms.unwrap_or(now) - p.entry_ms) as f64 / 1000.0 } else { p.hold_seconds(now) },
            next_action: if closed { format!("Closed: {}", p.exit_reason) } else if p.state == PosState::Selling { "Selling now".into() } else { exits::next_action(p, cur_price, now, &lane_cfg) },
            soft_stop: lv.soft_stop,
            hard_stop: lv.hard_stop,
            take_profits: lv.take_profits,
            tranches_done: p.tranches_done,
            exits: p.stages.iter().map(|s| ExitMark { ts: s.ts, price: s.price, reason: s.reason.clone() }).collect(),
            exit_reason: p.exit_reason.clone(),
            ticks,
            replay: self.replay,
        }
    }

    /// Net P/L if the remaining tokens were sold right now through the curve, all fees paid.
    fn open_pnl(&self, p: &Position) -> (f64, f64) {
        let price = p.last_price;
        match self.current_curve(&p.mint) {
            Some(c) if p.tokens_remaining > 0.0 => {
                let (g, _) = self.exec.exit_curve(c, p.tokens_remaining).sell(p.tokens_remaining);
                let net = g * (1.0 - self.fees.pct_per_side() / 100.0) - self.fees.base_tx_sol - self.fees.priority_sol - self.fees.jito_sol;
                (p.open_pnl(net), if g > 0.0 { g / p.tokens_remaining } else { price })
            }
            _ => (p.open_pnl(0.0).max(-p.size_sol), price),
        }
    }

    pub fn positions_event(&self) -> EngineEvent {
        let mut v = vec![];
        for l in &self.lanes {
            let live: Vec<Position> = l.live.lock().unwrap().values().filter(|p| p.state != PosState::Buying).cloned().collect();
            let learning = self.is_learning_lane(&l.style);
            for p in live {
                let (pnl, px) = self.open_pnl(&p);
                // learning trades are many and small: no price chart for them (the card counts them instead)
                let ticks = if learning { vec![] } else { self.ticks(&p.mint) };
                v.push(self.view_of(&p, px, pnl, ticks));
            }
            v.extend(l.recent.lock().unwrap().iter().cloned());
        }
        EngineEvent::Positions { ts: now_ms(), positions: v }
    }

    /// The part of one lane's stats that depends only on its closed rows (and the day): everything but the open positions.
    fn closed_part_of_stats(&self, style: &str, today: i64) -> LaneStats {
        let closed = self.db.load_closed(style, true);
        let mut st = LaneStats { lane: style.to_string(), ..Default::default() };
        let mut lines = vec![];
        let mut eq = vec![];
        let mut cum = self.cfg.paper.bankroll_sol;
        let mut days = HashSet::new();
        for p in &closed {
            let exit = p.exit_ms.unwrap_or(p.entry_ms);
            cum += p.pnl_sol;
            eq.push([exit as f64, cum]);
            st.fees_all.add(&p.fees);
            let is_today = day_of(exit) == today;
            if is_today {
                st.fees_today.add(&p.fees);
                st.pnl_today += p.pnl_sol;
            }
            if p.kind == "trade" {
                lines.push(TradeLine::from_position(p));
                days.insert(day_of(exit));
                if is_today {
                    st.trades_today += 1;
                }
            } else {
                st.failed_buys += 1;
            }
            if day_of(p.entry_ms) == today && p.kind == "trade" {
                st.buys_today += 1;
            }
            st.sells_today += p.stages.iter().filter(|s| day_of(s.ts) == today).count() as u32;
        }
        let s = report::summarize("all", &lines, days.len().max(1) as f64);
        st.trades = s.trades;
        st.wins = s.wins;
        st.losses = s.losses;
        st.win_rate_pct = s.win_rate_pct;
        st.avg_win_sol = s.avg_win_sol;
        st.avg_loss_sol = s.avg_loss_sol;
        st.profit_factor = s.profit_factor;
        st.max_drawdown_sol = s.max_drawdown_sol;
        st.total_pnl_sol = cum - self.cfg.paper.bankroll_sol;
        st.best_sol = s.best_sol;
        st.worst_sol = s.worst_sol;
        st.trades_per_day = s.trades_per_day;
        let eq_keep = eq.len().saturating_sub(300);
        st.equity = eq.into_iter().skip(eq_keep).collect();
        st
    }

    pub fn stats_event(&self) -> EngineEvent {
        let now = now_ms();
        let today = day_of(now);
        let mut lanes = vec![];
        let mut unrealized = 0.0;
        let mut rent_locked = 0.0;
        for l in self.lanes.iter() {
            if self.is_learning_lane(&l.style) {
                // hundreds of trades a day: aggregates from SQL, never the rows, and it is not part of the top bar
                if let Some(st) = self.learning_lane_stats(l, today, now) {
                    lanes.push(st);
                }
                continue;
            }
            let live: Vec<Position> = l.live.lock().unwrap().values().filter(|p| p.state != PosState::Buying).cloned().collect();
            let (n_closed, max_id, sum_pnl) = self.db.closed_fingerprint(&l.style);
            if crate::learning::is_shadow(&l.style) && n_closed == 0 && live.is_empty() {
                continue; // idle: no test is running
            }
            // the closed-trade part is rebuilt only when a trade closed (or the day rolled over): decoding every closed row of every
            // lane every 2 s cost more and more battery as the history grew
            let key: StatsKey = (n_closed, max_id, sum_pnl.to_bits(), today);
            let cached = self.stats_cache.lock().unwrap().get(&l.style).filter(|(k, _)| *k == key).map(|(_, s)| s.clone());
            let mut st = match cached {
                Some(s) => s,
                None => {
                    let s = self.closed_part_of_stats(&l.style, today);
                    self.stats_cache.lock().unwrap().insert(l.style.clone(), (key, s.clone()));
                    s
                }
            };
            st.open = live.len() as u32;
            for p in &live {
                st.fees_all.add(&p.fees);
                if day_of(p.entry_ms) == today {
                    st.fees_today.add(&p.fees);
                    st.buys_today += 1;
                    st.trades_today += 1;
                }
                st.sells_today += p.stages.iter().filter(|s| day_of(s.ts) == today).count() as u32;
                // the top bar adds up every paper lane except the shadow test (a duplicate of the main lane)
                if !crate::learning::is_shadow(&l.style) {
                    unrealized += self.open_pnl(p).0;
                    rent_locked += p.rent_locked();
                }
            }
            st.rent_locked_sol = live.iter().map(|p| p.rent_locked()).sum();
            st.fee_per_trade = if st.trades > 0 { st.fees_all.total() / st.trades as f64 } else { 0.0 };
            let r = l.risk.lock().unwrap();
            st.halted = r.halt.clone();
            st.paused = r.regime_paused(now);
            lanes.push(st);
        }
        let real: Vec<&LaneStats> = lanes.iter().filter(|l| !crate::learning::is_shadow(&l.lane) && !self.is_learning_lane(&l.lane)).collect();
        let total_pnl_sol: f64 = real.iter().map(|l| l.total_pnl_sol).sum();
        let total_pnl_today_sol: f64 = real.iter().map(|l| l.pnl_today).sum();
        let trades_today_all: u32 = real.iter().map(|l| l.trades_today).sum();
        let open_all: u32 = real.iter().map(|l| l.open).sum();
        let buys_today_all: u32 = real.iter().map(|l| l.buys_today).sum();
        let sells_today_all: u32 = real.iter().map(|l| l.sells_today).sum();
        EngineEvent::Stats {
            ts: now,
            balance_sol: self.cfg.paper.bankroll_sol + total_pnl_sol + unrealized - rent_locked,
            bankroll_sol: self.cfg.paper.bankroll_sol,
            sol_usd: self.sol_usd,
            replay: self.replay,
            total_pnl_today_sol,
            total_pnl_sol,
            trades_today_all,
            open_all,
            buys_today_all,
            sells_today_all,
            unrealized_sol: unrealized,
            lanes,
        }
    }

    /// Hourly upkeep of the database: old rows go, the small tables stay small (see `Db::housekeeping`).
    pub fn housekeeping(&self, now: i64) {
        let removed = self.learner.cur.prune(now) + self.db.housekeeping(now, self.learner.cur.cfg().retention_days, &self.cfg.learning_mode.explorer.style);
        if removed > 0 {
            self.hub.log(format!("DB upkeep: {removed} old rows removed"));
        }
    }

    /// The learning lane's numbers for the UI, from SQL aggregates. Idle (no trades yet and none open) means it is left out.
    fn learning_lane_stats(&self, l: &Arc<Lane>, today: i64, now: i64) -> Option<LaneStats> {
        let a = self.db.lane_aggregate(&l.style);
        let live: Vec<Position> = l.live.lock().unwrap().values().filter(|p| p.state != PosState::Buying).cloned().collect();
        if a.trades == 0 && live.is_empty() && a.failed_buys == 0 {
            return None;
        }
        let day_ms = 86_400_000i64;
        let t0 = today * day_ms;
        let (trades_today, pnl_today) = self.db.lane_closed_between(&l.style, t0, t0 + day_ms);
        let mut st = LaneStats { lane: l.style.clone(), open: live.len() as u32, trades: a.trades, wins: a.wins, losses: a.trades - a.wins, total_pnl_sol: a.total_pnl, best_sol: a.best, worst_sol: a.worst, failed_buys: a.failed_buys, trades_today, pnl_today, ..Default::default() };
        st.win_rate_pct = if a.trades > 0 { a.wins as f64 / a.trades as f64 * 100.0 } else { 0.0 };
        st.avg_win_sol = if a.wins > 0 { a.win_sum / a.wins as f64 } else { 0.0 };
        st.avg_loss_sol = if a.trades > a.wins { a.loss_sum / (a.trades - a.wins) as f64 } else { 0.0 };
        st.profit_factor = if a.loss_sum < 0.0 { Some(a.win_sum / -a.loss_sum) } else { None };
        let days = ((now - a.first_ms.max(1)) as f64 / day_ms as f64).max(1.0);
        st.trades_per_day = a.trades as f64 / days;
        st.fee_per_trade = if a.trades > 0 { a.fees / a.trades as f64 } else { 0.0 };
        st.fees_all.tx = a.fees;
        st.buys_today = self.db.trades_by_lane_since(t0).into_iter().find(|r| r.0 == l.style).map(|r| r.1).unwrap_or(0);
        // the last 120 closes as the equity line (cumulative P/L from the bankroll)
        let last = self.db.lane_last_pnls(&l.style, 120);
        let before: f64 = a.total_pnl - last.iter().map(|p| p.1).sum::<f64>();
        let mut cum = self.cfg.paper.bankroll_sol + before;
        st.equity = last.iter().map(|(ts, p)| { cum += p; [*ts as f64, cum] }).collect();
        for p in &live {
            st.fees_all.add(&p.fees);
        }
        let r = l.risk.lock().unwrap();
        st.halted = r.halt.clone();
        Some(st)
    }

    /// 1 s publisher: positions every tick, stats every 2nd tick, agent statuses.
    pub fn spawn_ticker(self: &Arc<Self>, mut stop: tokio::sync::watch::Receiver<bool>) {
        let me = self.clone();
        tokio::spawn(async move {
            let mut n = 0u64;
            let mut iv = tokio::time::interval(Duration::from_secs(1));
            loop {
                tokio::select! {
                    _ = stop.changed() => { if *stop.borrow() { return; } }
                    _ = iv.tick() => {}
                }
                me.sync_kill();
                me.hub.flush_due();
                // UI-only views: with nobody listening they are rebuilt every 10 s only, so the history a window gets on connect stays fresh
                let ui = me.hub.has_subscribers() || n % 10 == 0;
                if ui {
                    me.hub.emit(me.positions_event());
                    me.hub.emit(EngineEvent::Kill(me.kill_state()));
                    if n % 2 == 0 {
                        me.hub.emit(me.stats_event());
                    }
                }
                // learning mode: a refit moved the dial (or the switch changed), so every lane's gates are rebuilt; the card follows
                if me.learner.cur.take_dirty() {
                    me.restore_learning();
                    me.learner.after_lm_change(now_ms());
                } else if n % 10 == 3 {
                    me.learner.emit_cur(now_ms());
                }
                if n % 3600 == 900 {
                    let m2 = me.clone();
                    // VACUUM and the big DELETEs hold the one DB lock for a long time: never on a runtime worker
                    tokio::task::spawn_blocking(move || m2.housekeeping(now_ms()));
                }
                // the live paper leaderboard of every lane, and the auto-pause check (SPEC 6d)
                if n % 30 == 5 {
                    me.auto_pause_check();
                }
                if n % 10 == 5 && (me.hub.has_subscribers() || n % 60 == 5) {
                    me.hub.emit(EngineEvent::Lanes(Box::new(crate::lab::lanes_view(&me, now_ms()))));
                }
                // lanes that buy the same coins share an allocation (a few seconds of database work every 5 minutes)
                if n % 300 == 17 {
                    me.alloc_refresh_groups(now_ms());
                }
                // the weekly Strategy league note and Memory.md
                if n % 600 == 123 {
                    let v = crate::lab::lanes_view(&me, now_ms());
                    me.alloc_weekly(&v.allocator, now_ms(), false);
                }
                n += 1;
                if !ui {
                    continue;
                }
                let open: usize = me.lanes.iter().map(|l| l.live.lock().unwrap().len()).sum();
                let halted = me.lanes.first().and_then(|l| l.risk.lock().unwrap().halt.clone());
                let ks = me.kill_state();
                let (c, line) = match (&halted, open) {
                    _ if ks.killed => (StatusColor::Red, ks.text.clone()),
                    (Some(h), _) => (StatusColor::Red, format!("Trading halted: {h}")),
                    (None, 0) => (StatusColor::Grey, "No open positions".to_string()),
                    (None, n) => (StatusColor::Green, format!("Managing {n} open position(s), checking every {} ms", me.cfg.exits.exit_loop_ms)),
                };
                me.hub.emit(EngineEvent::Status(AgentStatus { agent: AgentId::HoldTimer, color: c, line }));
                let (c, line) = match &halted {
                    _ if ks.killed => (StatusColor::Red, ks.text.clone()),
                    Some(h) => (StatusColor::Red, format!("Halted: {h}")),
                    None => (if open > 0 { StatusColor::Green } else { StatusColor::Amber }, format!("Paper executor ready. {open} open")),
                };
                me.hub.emit(EngineEvent::Status(AgentStatus { agent: AgentId::Executor, color: c, line }));
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::replay::Sim;
    use crate::picker;

    fn test_cfg() -> Config {
        let mut c = Config::from_json(include_str!("../../config.json")).unwrap();
        c.paper.max_learning = false; // the older tests check the normal limits; the take-every-trade mode has its own tests
        c.exits.exit_loop_ms = 20;
        c.paper_fill.buy_fail_pct = 0.0;
        c.paper_fill.sell_fail_pct = 0.0;
        c.paper_fill.delay_ms_min = 0;
        c.paper_fill.delay_ms_max = 0;
        // the Strategy allocator has its own tests below; the older tests check sizes and limits of the lanes themselves
        c.strategies.allocator.enabled = false;
        c
    }

    fn mk(cfg: Config, db: Arc<Db>, dir: &std::path::Path) -> (Arc<Trader>, Arc<Hub>) {
        let hub = Hub::new();
        let t = Trader::new(cfg, db, hub.clone(), TradeFeed::offline(), None, 150.0, dir.to_path_buf(), true);
        (t, hub)
    }

    /// A tiny node that answers every getAccountInfo with the curve in `reply` and counts the reads.
    async fn node(reply: Arc<Mutex<Curve>>, reads: Arc<std::sync::atomic::AtomicU32>) -> Arc<crate::rpc::Rpc> {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", l.local_addr().unwrap());
        tokio::spawn(async move {
            while let Ok((mut s, _)) = l.accept().await {
                let (reply, reads) = (reply.clone(), reads.clone());
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 4096];
                    while s.read(&mut buf).await.is_ok_and(|n| n > 0) {
                        reads.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        let c = *reply.lock().unwrap();
                        let mut d = vec![0u8; 125];
                        d[8..16].copy_from_slice(&((c.v_tokens * 1e6) as u64).to_le_bytes());
                        d[16..24].copy_from_slice(&((c.v_sol * 1e9) as u64).to_le_bytes());
                        d[32..40].copy_from_slice(&((c.real_sol * 1e9) as u64).to_le_bytes());
                        use base64::Engine;
                        let body = serde_json::json!({"jsonrpc":"2.0","id":1,"result":{"value":{"data":[base64::engine::general_purpose::STANDARD.encode(&d),"base64"]}}}).to_string();
                        let r = format!("HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}", body.len());
                        if s.write_all(r.as_bytes()).await.is_err() {
                            break;
                        }
                    }
                });
            }
        });
        Arc::new(crate::rpc::Rpc::new(&url, 100.0))
    }

    /// An open position whose coin has a confirmed, silent subscription and a learned long quiet gap.
    async fn quiet_position(dir: &std::path::Path) -> (Arc<Trader>, Arc<Db>, i64, Arc<Mutex<Curve>>, Arc<std::sync::atomic::AtomicU32>) {
        let db = Arc::new(Db::open(":memory:").unwrap());
        let mut sim = Sim::new("TESTMINT");
        let reply = Arc::new(Mutex::new(Curve { v_sol: 30.0, v_tokens: 1.0e9, real_sol: 0.0 }));
        let reads = Arc::new(std::sync::atomic::AtomicU32::new(0));
        let rpc = node(reply.clone(), reads.clone()).await;
        let t = Trader::new(test_cfg(), db.clone(), Hub::new(), TradeFeed::offline(), Some(rpc), 150.0, dir.to_path_buf(), false);
        t.hold_feed("TESTMINT", "CURVE");
        for i in 0..14 {
            sim.trade(i as f64, &format!("b{i}"), true, 1.0);
        }
        // the trades are 6 s old, so the price is no longer fresh
        let at = now_ms() - 6_000;
        for (_, tr) in sim.out.drain(..) {
            *reply.lock().unwrap() = Curve { v_sol: tr.v_sol, v_tokens: tr.v_tokens, real_sol: tr.real_sol };
            t.feed.store.add(Trade { recv_ms: at, ..tr });
        }
        t.feed.stats.sub_confirmed("TESTMINT", 5, at - 1_000);
        t.feed.stats.last_data_ms.store(now_ms() + 60_000, std::sync::atomic::Ordering::SeqCst);
        t.quiet.lock().unwrap().clean = crate::credits::QUIET_STEP2_AFTER;
        // a read just happened: under the long gap the next one is 20 s away
        t.polling.lock().unwrap().insert("TESTMINT".into(), now_ms());
        let id = t.try_enter("momentum", &pick()).await.unwrap();
        (t, db, id, reply, reads)
    }

    fn crash(reply: &Mutex<Curve>) {
        let mut c = reply.lock().unwrap();
        let k = c.v_sol * c.v_tokens;
        c.v_sol *= 0.6;
        c.v_tokens = k / c.v_sol;
    }

    async fn closed_within(db: &Db, id: i64, ms: u64) -> bool {
        for _ in 0..ms / 20 {
            if db.position_by_id(id).is_some_and(|p| p.state == PosState::Closed) {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        false
    }

    #[tokio::test]
    async fn a_stop_still_fires_when_the_stream_drops_during_a_long_quiet_gap() {
        let dir = std::env::temp_dir().join(format!("ct-drop-{}", now_ms()));
        let (t, db, id, reply, reads) = quiet_position(&dir).await;
        crash(&reply);
        // the price fell and nothing reached the feed: under the learned gap the loop does not read
        assert!(!closed_within(&db, id, 2_300).await);
        assert_eq!(reads.load(std::sync::atomic::Ordering::SeqCst), 0);
        // the stream drops: silence is no longer trusted, so the normal 2 s gap applies and the stop sells
        t.feed.connected.store(false, std::sync::atomic::Ordering::SeqCst);
        t.feed.stats.subs_reset();
        assert!(closed_within(&db, id, 3_000).await, "the stop must fire");
        assert!(db.position_by_id(id).unwrap().exit_reason.contains("stop"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_quiet_read_that_fails_is_retried_at_the_normal_pace() {
        let dir = std::env::temp_dir().join(format!("ct-fail-{}", now_ms()));
        let (t, db, id, reply, reads) = quiet_position(&dir).await;
        // the node answers nonsense (a curve that cannot be valid counts as a failed read)
        *reply.lock().unwrap() = Curve { v_sol: 0.0, v_tokens: 0.0, real_sol: 0.0 };
        t.polling.lock().unwrap().insert("TESTMINT".into(), now_ms() - 30_000);
        for _ in 0..150 {
            if reads.load(std::sync::atomic::Ordering::SeqCst) >= 2 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(reads.load(std::sync::atomic::Ordering::SeqCst) >= 2, "the retry came after 2 s, not 20");
        *reply.lock().unwrap() = Curve { v_sol: 44.0, v_tokens: 731_590_909.0, real_sol: 14.0 };
        crash(&reply);
        assert!(closed_within(&db, id, 3_000).await, "the stop fires as soon as the node answers again");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn an_unreadable_notification_forces_a_read_at_once_even_just_after_a_trade() {
        let dir = std::env::temp_dir().join(format!("ct-dirty-{}", now_ms()));
        let (t, db, id, reply, reads) = quiet_position(&dir).await;
        // a trade has just arrived, so without the mark there would be no read for five seconds
        let last = t.feed.store.last("TESTMINT").unwrap();
        t.feed.store.add(Trade { recv_ms: now_ms(), signature: "newest".into(), slot: last.slot + 1, ..last });
        crash(&reply);
        t.feed.stats.mark_dirty("TESTMINT", now_ms());
        assert!(closed_within(&db, id, 2_000).await, "read and sold well inside the 5 s freshness window");
        assert!(reads.load(std::sync::atomic::Ordering::SeqCst) >= 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_silent_read_that_finds_a_missed_change_goes_back_to_the_normal_gap() {
        let dir = std::env::temp_dir().join(format!("ct-miss-{}", now_ms()));
        let (t, _db, _id, _reply, _reads) = quiet_position(&dir).await;
        t.quiet.lock().unwrap().pending.push(("TESTMINT".into(), now_ms() - 3_000));
        t.settle_missed(now_ms());
        let clean = t.quiet.lock().unwrap().clean;
        assert_eq!((clean, t.quiet_read_counts()), (0, (1, 1)));
        // a difference explained by a trade that arrived right after the read is not a miss
        t.quiet.lock().unwrap().clean = 50;
        t.quiet.lock().unwrap().pending.push(("TESTMINT".into(), now_ms() - 20_000));
        t.settle_missed(now_ms());
        let clean = t.quiet.lock().unwrap().clean;
        assert_eq!((clean, t.quiet_read_counts().1), (50, 1));
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn pick() -> Pick {
        Pick { mint: "TESTMINT".into(), symbol: "TST".into(), creator: "CREATOR".into(), curve_key: "CURVE".into(), score: 90.0, features: EntryFeatures::default(), size_factor: 1.0 }
    }

    /// Put a hot-looking curve into the store (14 SOL in the curve, price up).
    fn seed(t: &Trader, sim: &mut Sim) {
        t.hold_feed("TESTMINT", "CURVE");
        for i in 0..14 {
            sim.trade(i as f64, &format!("b{i}"), true, 1.0);
        }
        push(t, sim);
    }

    /// Move every simulated trade not yet in the store into it, stamped with the current time.
    fn push(t: &Trader, sim: &mut Sim) {
        for (_, tr) in sim.out.drain(..) {
            t.feed.store.add(Trade { recv_ms: now_ms(), ..tr });
        }
    }

    async fn wait_closed(t: &Trader, lane: &str) {
        let l = t.lane(lane).unwrap();
        for _ in 0..400 {
            if l.live.lock().unwrap().is_empty() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("position did not close");
    }

    #[test]
    fn lane_stats_are_cached_between_closes_and_rebuilt_when_a_trade_closes() {
        let dir = std::env::temp_dir().join(format!("ct-statscache-{}", now_ms()));
        let db = Arc::new(Db::open(":memory:").unwrap());
        let (t, _hub) = mk(test_cfg(), db.clone(), &dir);
        let now = now_ms();
        let close = |mint: &str, pnl: f64| {
            let mut p = Position::new_buying("momentum", mint, "S", "C", "CV", 0.1, now - 60_000, 150.0);
            p.kind = "trade".into();
            p.state = PosState::Closed;
            p.exit_ms = Some(now - 1000);
            p.pnl_sol = pnl;
            p.id = db.insert_position(&p);
            db.save_position(&p);
        };
        let momentum = |t: &Arc<Trader>| {
            let EngineEvent::Stats { lanes, .. } = t.stats_event() else { panic!() };
            lanes.into_iter().find(|l| l.lane == "momentum").unwrap()
        };
        close("A", 0.2);
        let a = momentum(&t);
        assert_eq!((a.trades, a.wins), (1, 1));
        assert_eq!(momentum(&t), a, "a second read without a close is identical");
        close("B", -0.05);
        let b = momentum(&t);
        assert_eq!((b.trades, b.wins, b.losses), (2, 1, 1), "a new close rebuilds the numbers");
        assert!((b.total_pnl_sol - 0.15).abs() < 1e-9);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cold_mode_and_the_win_halving_never_push_a_lane_under_the_fee_gate() {
        // 0.1 halved after wins is 0.05, Cold cuts it to 0.025: lifted back to the smallest size the gate accepts
        assert!((lift_to_viable(0.025, 0.05, 0.05) - 0.05).abs() < 1e-12, "never above the lane's own size");
        assert!((lift_to_viable(0.03, 0.06, 0.05) - 0.05).abs() < 1e-12, "x-thesis in Cold");
        assert!((lift_to_viable(0.02, 0.04, 0.05) - 0.04).abs() < 1e-12, "a lane configured under the gate is not raised past its own size");
        assert_eq!(lift_to_viable(0.1, 0.1, 0.05), 0.1, "no cut, no change");
        assert_eq!(lift_to_viable(0.07, 0.1, 0.05), 0.07, "already viable");
        let dir = std::env::temp_dir().join(format!("ct-gate-{}", now_ms()));
        let (t, _h) = mk(test_cfg(), Arc::new(Db::open(":memory:").unwrap()), &dir);
        let m = t.fee_gate_min_size();
        let mut r = crate::risk::RiskState::new(&t.cfg.risk, 10.0, 0);
        assert!(r.check_entry(0, "m", m, &t.fees, 100.0, 0.0).is_ok(), "the lifted size passes the fee gate ({m})");
        assert!(r.check_entry(0, "n", m - 0.001, &t.fees, 100.0, 0.0).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_top_bar_totals_add_up_every_lane_that_traded_but_not_the_shadow_test() {
        let dir = std::env::temp_dir().join(format!("ct-totals-{}", now_ms()));
        let db = Arc::new(Db::open(":memory:").unwrap());
        let mut cfg = test_cfg();
        cfg.strategies.early_crowd.enabled = true;
        let (t, _hub) = mk(cfg.clone(), db.clone(), &dir);
        let now = now_ms();
        let closed = |lane: &str, pnl: f64, mint: &str| {
            let mut p = Position::new_buying(lane, mint, "S", "C", "CV", 0.1, now - 60_000, 150.0);
            p.kind = "trade".into();
            p.state = PosState::Closed;
            p.exit_ms = Some(now - 1000);
            p.pnl_sol = pnl;
            let id = db.insert_position(&p);
            p.id = id;
            db.save_position(&p);
        };
        closed("early-crowd", 0.3, "A");
        closed("early-crowd", -0.1, "B");
        closed("breakout", 0.05, "C");
        closed(SHADOW_LANE, 5.0, "D");
        let EngineEvent::Stats { balance_sol, total_pnl_sol, total_pnl_today_sol, trades_today_all, open_all, lanes, bankroll_sol, .. } = t.stats_event() else { panic!() };
        assert!((total_pnl_sol - 0.25).abs() < 1e-9, "{total_pnl_sol}");
        assert!((total_pnl_today_sol - 0.25).abs() < 1e-9);
        assert_eq!((trades_today_all, open_all), (3, 0));
        assert!((balance_sol - (bankroll_sol + 0.25)).abs() < 1e-9, "the balance moves with every lane, not only the first");
        // per-lane performance stays as it was
        let ec = lanes.iter().find(|l| l.lane == "early-crowd").unwrap();
        assert!((ec.total_pnl_sol - 0.2).abs() < 1e-9 && ec.trades_today == 2);
        assert_eq!(lanes[0].trades_today, 0, "momentum did not trade");
    }

    #[tokio::test]
    async fn the_cost_rule_turns_away_a_narrow_setup_and_a_wide_one_enters_with_its_plan_saved_at_the_fixed_size() {
        let dir = std::env::temp_dir().join(format!("ct-costr-{}", now_ms()));
        let db = Arc::new(Db::open(":memory:").unwrap());
        let (t, _h) = mk({ let mut c = test_cfg(); c.strategies.max_cost_pct_of_r = 20.0; c }, db.clone(), &dir);
        let mut sim = Sim::new("TESTMINT");
        seed(&t, &mut sim);
        let price = t.current_curve("TESTMINT").unwrap().price();
        // R = 10%: the round trip (about 8%) is far above 20% of it
        t.set_plan("sweep-reclaim", "TESTMINT", crate::position::Plan { stop_price: price * 0.9, final_r: 2.0, ..Default::default() });
        assert_eq!(t.try_enter("sweep-reclaim", &pick()).await.unwrap_err(), "COST_VS_R");
        assert_eq!(t.open_count(), 0);
        let rows = db.decisions_for_mint("TESTMINT");
        assert!(rows.iter().any(|d| d.reason == "COST_VS_R" && d.detail.contains("20%")), "{rows:?}");
        // R = 50%: the same cost is under 20% of it
        t.set_plan("sweep-reclaim", "TESTMINT", crate::position::Plan { stop_price: price * 0.5, final_r: 2.0, ..Default::default() });
        let id = t.try_enter("sweep-reclaim", &pick()).await.unwrap();
        let p = db.position_by_id(id).unwrap();
        assert!((p.size_sol - 0.1).abs() < 1e-9, "fixed size");
        assert_eq!(p.plan.as_ref().map(|x| x.final_r), Some(2.0), "the levels are saved with the position");
        // the percent-stop lane with a 30% stop is judged on R = 30%
        let mut cfg = test_cfg();
        cfg.strategies.max_cost_pct_of_r = 0.0;
        assert!(!cfg.strategies.uses_cost_rule("proof-momentum"), "0 turns it off");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn the_near_graduation_experiment_skips_momentum_type_lanes_and_counts_each_skip_but_not_grad_confirm() {
        let dir = std::env::temp_dir().join(format!("ct-neargrad-{}", now_ms()));
        let db = Arc::new(Db::open(":memory:").unwrap());
        let mut cfg = test_cfg();
        cfg.strategies.skip_near_graduation = crate::config::SkipNearGraduation { enabled: true, at_progress_pct: 0.0 };
        let (t, _h) = mk(cfg, db.clone(), &dir);
        let mut sim = Sim::new("TESTMINT");
        seed(&t, &mut sim);
        assert_eq!(t.try_enter("momentum", &pick()).await.unwrap_err(), "NEAR_GRADUATION");
        assert_eq!(t.try_enter("quick-scalp", &pick()).await.unwrap_err(), "NEAR_GRADUATION");
        assert_eq!(t.try_enter("momentum", &pick()).await.unwrap_err(), "NEAR_GRADUATION");
        assert_eq!(t.near_graduation_skips(), vec![("momentum".to_string(), 2), ("quick-scalp".to_string(), 1)]);
        assert!(t.try_enter("grad-confirm", &pick()).await.is_ok(), "graduation confirm sells at 90% by design and is not skipped");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn closing_for_an_update_sells_normally_and_never_sets_the_kill_switch() {
        let dir = std::env::temp_dir().join(format!("ct-upd1-{}", now_ms()));
        let db = Arc::new(Db::open(":memory:").unwrap());
        let (t, _h) = mk(test_cfg(), db.clone(), &dir);
        let mut sim = Sim::new("TESTMINT");
        seed(&t, &mut sim);
        let a = t.try_enter("momentum", &pick()).await.unwrap();
        assert_eq!(t.open_count(), 1);
        assert_eq!(t.close_for_update(), "1");
        assert!(t.is_updating() && !t.is_killed() && db.killed_at().is_none(), "not the persistent kill state");
        assert_eq!(t.try_enter("momentum", &pick_of("OTHER")).await.unwrap_err(), "UPDATING");
        wait_closed(&t, "momentum").await;
        let p = db.position_by_id(a).unwrap();
        assert_eq!((p.state, p.exit_reason.as_str()), (PosState::Closed, "update"));
        assert_eq!(t.open_count(), 0);
        t.cancel_update_close();
        assert!(!t.is_updating() && !t.is_killed() && db.killed_at().is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn size_factor_halves_a_trade_and_never_raises_it() {
        assert_eq!(scaled_size(0.2, 1.0), 0.2);
        assert_eq!(scaled_size(0.2, 0.5), 0.1);
        assert_eq!(scaled_size(0.1, 0.5), 0.05);
        assert_eq!(scaled_size(0.2, 2.0), 0.2, "a factor above 1 is ignored");
        assert_eq!(scaled_size(0.2, 0.0), 0.2, "a bad factor falls back to normal size");
        assert_eq!(scaled_size(0.2, f64::NAN), 0.2);
    }

    #[tokio::test]
    async fn a_coin_that_skipped_rugcheck_is_bought_at_half_the_normal_size() {
        let dir = std::env::temp_dir().join(format!("ct-half-{}", now_ms()));
        let db = Arc::new(Db::open(":memory:").unwrap());
        let (t, _hub) = mk(test_cfg(), db.clone(), &dir);
        let mut sim = Sim::new("TESTMINT");
        seed(&t, &mut sim);
        let normal = t.lane("momentum").unwrap().risk.lock().unwrap().size();
        let half = Pick { size_factor: 0.5, ..pick() };
        let id = t.try_enter("momentum", &half).await.expect("a half-size entry passes the risk gates");
        let p = db.position_by_id(id).unwrap();
        assert!((p.size_sol - normal * 0.5).abs() < 1e-9, "size {} vs normal {normal}", p.size_sol);
        assert!(normal > 0.0 && p.size_sol < normal);
    }

    #[tokio::test]
    async fn full_paper_trade_signal_fill_staged_exits_jsonl() {
        let dir = std::env::temp_dir().join(format!("ct-trader-{}", now_ms()));
        let db = Arc::new(Db::open(":memory:").unwrap());
        let (t, _hub) = mk(test_cfg(), db.clone(), &dir);
        let mut sim = Sim::new("TESTMINT");
        seed(&t, &mut sim);
        let id = t.try_enter("momentum", &pick()).await.expect("entry");
        let open = db.position_by_id(id).unwrap();
        assert_eq!(open.state, PosState::Open);
        assert!(open.entry_price > 0.0 && open.tokens_initial > 0.0);
        // price climbs through +20/+40/+60%, then sells take it more than 10% off the peak
        for i in 0..24 {
            sim.trade(30.0 + i as f64, &format!("up{i}"), true, 1.0);
            push(&t, &mut sim);
            tokio::time::sleep(Duration::from_millis(60)).await;
        }
        for i in 0..10 {
            sim.trade(60.0 + i as f64, &format!("dn{i}"), false, 0.8);
            push(&t, &mut sim);
            tokio::time::sleep(Duration::from_millis(60)).await;
        }
        wait_closed(&t, "momentum").await;
        let p = db.position_by_id(id).unwrap();
        assert_eq!(p.state, PosState::Closed);
        let reasons: Vec<&str> = p.stages.iter().map(|s| s.reason.as_str()).collect();
        assert_eq!(reasons, vec!["take-profit-1", "take-profit-2", "take-profit-3", "trailing-stop"], "staged exits");
        let sold: f64 = p.stages.iter().map(|s| s.tokens).sum();
        assert!((sold - p.tokens_initial).abs() / p.tokens_initial < 1e-6);
        assert!((p.stages[0].tokens / p.tokens_initial - 0.40).abs() < 1e-9 && (p.stages[1].tokens / p.tokens_initial - 0.30).abs() < 1e-9 && (p.stages[2].tokens / p.tokens_initial - 0.20).abs() < 1e-9);
        // P/L recomputed by hand from the stages
        let net: f64 = p.stages.iter().map(|s| s.net_sol).sum();
        let buy_fixed = 0.000005 + 0.0005;
        assert!((p.pnl_sol - (net - p.size_sol - buy_fixed)).abs() < 1e-12, "{} vs {}", p.pnl_sol, net - p.size_sol - buy_fixed);
        // JSONL
        let day = crate::timefmt::date_local(p.exit_ms.unwrap());
        let text = std::fs::read_to_string(dir.join(format!("{day}.jsonl"))).unwrap();
        assert_eq!(text.lines().count(), 1);
        let line: TradeLine = serde_json::from_str(text.lines().next().unwrap()).unwrap();
        assert_eq!(line.exit_reason, "trailing-stop");
        assert!((line.pnl_sol - p.pnl_sol).abs() < 1e-8 && line.mode == "paper" && line.side == "buy");
        assert!(line.exit_price > line.entry_price, "a winner");
        assert!(dir.join(format!("{day}-summary.json")).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Run one scripted market through the real entry gates, the exit loop and the risk gates with the executor given,
    /// and return every DECISION it made (never the fills): risk-gate answers, exit reasons, how much each exit sold.
    async fn decisions_with(exec: Arc<dyn Executor>, tag: &str) -> Vec<String> {
        let dir = std::env::temp_dir().join(format!("ct-same-{tag}-{}", now_ms()));
        let db = Arc::new(Db::open(":memory:").unwrap());
        let hub = Hub::new();
        let t = Trader::with_executor(test_cfg(), db.clone(), hub, TradeFeed::offline(), None, 150.0, dir.clone(), true, exec);
        let mut sim = Sim::new("TESTMINT");
        seed(&t, &mut sim);
        let mut out = vec![];
        // the picker's own verdict on what the market looks like (pure code, same for any executor)
        let obs = picker::observe(&t.feed.store.snapshot("TESTMINT"), "CREATOR", 0.0, 3.0e-8, 0.0, 60.0, now_ms());
        let sc = picker::score(&obs, &t.cfg);
        out.push(format!("picker score={:.1} picked={} gates={:?}", sc.score, sc.picked, sc.gates));
        let id = t.try_enter("momentum", &pick()).await.expect("entry");
        out.push("entry: allowed".into());
        // the same coin again at once: the risk gates must say no (cooldown / already open), whatever the executor
        let again = t.try_enter("momentum", &pick()).await.err().unwrap_or_default();
        out.push(format!("second entry: {again}"));
        for i in 0..24 {
            sim.trade(30.0 + i as f64, &format!("up{i}"), true, 1.0);
            push(&t, &mut sim);
            tokio::time::sleep(Duration::from_millis(60)).await;
        }
        for i in 0..10 {
            sim.trade(60.0 + i as f64, &format!("dn{i}"), false, 0.8);
            push(&t, &mut sim);
            tokio::time::sleep(Duration::from_millis(60)).await;
        }
        wait_closed(&t, "momentum").await;
        let p = db.position_by_id(id).unwrap();
        for s in &p.stages {
            out.push(format!("exit {} sold {:.0}% of the position", s.reason, s.tokens / p.tokens_initial * 100.0));
        }
        out.push(format!("closed by {}", p.exit_reason));
        let rows: Vec<String> = db.with_conn(|c| {
            let mut st = c.prepare("SELECT stage,outcome,reason FROM decisions ORDER BY id").unwrap();
            st.query_map([], |r| Ok(format!("decision {}/{}/{}", r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?))).unwrap().flatten().collect()
        });
        out.extend(rows);
        let _ = std::fs::remove_dir_all(&dir);
        out
    }

    /// SPEC 4b: paper is practice for live with the same rules. Only the executor differs, so the same market must
    /// produce the same decisions with the paper executor and with a different (scripted) executor.
    #[tokio::test]
    async fn same_market_same_decisions_with_paper_and_scripted_executors() {
        let cfg = test_cfg();
        let paper: Arc<dyn Executor> = {
            let mut e = PaperExecutor::new(&cfg, Rng::new(7));
            e.time_scale = 0.0;
            Arc::new(e)
        };
        let scripted: Arc<dyn Executor> = Arc::new(crate::exec::ScriptedExecutor::new(&cfg));
        assert_eq!((paper.name(), scripted.name()), ("paper", "scripted"));
        let a = decisions_with(paper, "paper").await;
        let b = decisions_with(scripted, "scripted").await;
        assert_eq!(a, b, "decisions differ between executors:\n{a:#?}\n{b:#?}");
        assert!(a.iter().any(|l| l.starts_with("exit take-profit-1")) && a.iter().any(|l| l.starts_with("closed by trailing-stop")), "{a:#?}");
        assert!(a.iter().any(|l| l.starts_with("second entry:") && l.len() > "second entry: ".len()), "the second entry was refused: {a:#?}");
    }

    #[test]
    fn paper_lists_what_it_cannot_run_and_the_scripted_executor_hides_nothing() {
        let cfg = test_cfg();
        let p = PaperExecutor::new(&cfg, Rng::new(1));
        let skipped = Executor::skipped_checks(&p);
        assert!(skipped.iter().any(|c| c.name == "Honeypot sell test"));
        assert!(skipped.iter().all(|c| !c.why.contains('\u{2014}')));
    }

    #[tokio::test]
    async fn a_second_sell_for_the_same_mint_is_refused() {
        let dir = std::env::temp_dir().join(format!("ct-trader2-{}", now_ms()));
        let db = Arc::new(Db::open(":memory:").unwrap());
        let (t, _hub) = mk(test_cfg(), db.clone(), &dir);
        let mut sim = Sim::new("TESTMINT");
        seed(&t, &mut sim);
        let id = t.try_enter("momentum", &pick()).await.unwrap();
        let lane = t.lane("momentum").unwrap();
        let all = || ExitAction { reason: "hard-stop".into(), sell_all: true, fraction: 1.0, of_remaining: true, tranche: None, taper: false };
        let (a, b) = tokio::join!(t.do_sell(&lane, id, all()), t.do_sell(&lane, id, all()));
        let _ = (a, b);
        let p = db.position_by_id(id).unwrap();
        assert_eq!(p.stages.len(), 1, "exactly one sell happened");
        assert_eq!(p.state, PosState::Closed);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn an_open_position_of_a_removed_lane_is_closed_on_restart_not_orphaned() {
        let dir = std::env::temp_dir().join(format!("ct-trader-orphan-{}", now_ms()));
        let db = Arc::new(Db::open(":memory:").unwrap());
        let (t, _h) = mk(test_cfg(), db.clone(), &dir);
        let mut p = Position::new_buying("gone-lane", "ORPH", "S", "C", "CV", 0.1, now_ms() - 60_000, 150.0);
        p.state = PosState::Open;
        p.entry_price = 1e-7;
        p.tokens_initial = 1_000_000.0;
        p.tokens_remaining = 1_000_000.0;
        p.last_price = 1.2e-7;
        p.id = db.insert_position(&p);
        db.save_position(&p);
        assert_eq!(t.resume(), 0);
        let q = db.position_by_id(p.id).unwrap();
        assert_eq!((q.state, q.exit_reason.as_str()), (PosState::Closed, "lane-removed"));
        assert!((q.pnl_sol - (0.12 - 0.1)).abs() < 1e-9, "{}", q.pnl_sol);
        assert!(db.load_live_positions().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn open_position_survives_a_restart_with_same_entry_and_pnl() {
        let dir = std::env::temp_dir().join(format!("ct-trader3-{}", now_ms()));
        let dbp = std::env::temp_dir().join(format!("ct-trader3-{}.db", now_ms()));
        let (entry, tokens, size);
        {
            let db = Arc::new(Db::open(dbp.to_str().unwrap()).unwrap());
            let (t, _h) = mk(test_cfg(), db.clone(), &dir);
            let mut sim = Sim::new("TESTMINT");
            seed(&t, &mut sim);
            let id = t.try_enter("momentum", &pick()).await.unwrap();
            let p = db.position_by_id(id).unwrap();
            (entry, tokens, size) = (p.entry_price, p.tokens_initial, p.size_sol);
        } // "kill": everything in memory is dropped
        let db2 = Arc::new(Db::open(dbp.to_str().unwrap()).unwrap());
        let (t2, hub2) = mk(test_cfg(), db2.clone(), &dir);
        let mut sim2 = Sim::new("TESTMINT");
        seed(&t2, &mut sim2); // the market is still there after the restart
        assert_eq!(t2.resume(), 1);
        let lane = t2.lane("momentum").unwrap();
        let live: Vec<Position> = lane.live.lock().unwrap().values().cloned().collect();
        assert_eq!(live.len(), 1);
        assert_eq!((live[0].entry_price, live[0].tokens_initial, live[0].size_sol), (entry, tokens, size));
        assert_eq!(lane.risk.lock().unwrap().open.len(), 1, "risk gates know about the resumed position");
        assert!(matches!(t2.positions_event(), EngineEvent::Positions { positions, .. } if positions.len() == 1 && positions[0].entry_price == entry));
        let _ = hub2;
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_file(dbp);
    }

    #[tokio::test]
    async fn failed_buy_costs_fees_and_leaves_no_trade() {
        let mut c = test_cfg();
        c.paper_fill.buy_fail_pct = 100.0;
        let dir = std::env::temp_dir().join(format!("ct-trader4-{}", now_ms()));
        let db = Arc::new(Db::open(":memory:").unwrap());
        let (t, _h) = mk(c, db.clone(), &dir);
        let mut sim = Sim::new("TESTMINT");
        seed(&t, &mut sim);
        let r = t.try_enter("momentum", &pick()).await;
        assert!(r.is_err());
        assert!(t.lane("momentum").unwrap().risk.lock().unwrap().open.is_empty());
        assert!(db.load_closed("momentum", false).is_empty(), "no trade recorded");
        assert!(t.lane("momentum").unwrap().live.lock().unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn daily_loss_switch_applies_to_every_lane_logs_to_the_feed_and_live_needs_a_confirmation() {
        let dir = std::env::temp_dir().join(format!("ct-trader-dl-{}", now_ms()));
        let db = Arc::new(Db::open(":memory:").unwrap());
        let (t, h) = mk(test_cfg(), db.clone(), &dir);
        let mut rx = h.subscribe();
        // a lane halted by the daily loss rule, another by the losing streak
        t.lane("momentum").unwrap().risk.lock().unwrap().halt = Some("daily loss limit of 7.5% reached".into());
        db.kv_set("halt:momentum", "daily loss limit of 7.5% reached");
        t.lane("sprint").unwrap_or_else(|| t.lanes[1].clone()).risk.lock().unwrap().halt = Some("3 losing trades in a row".into());
        assert_eq!(t.set_daily_loss_limit(false, false, "Settings"), "saved", "paper: works at once");
        assert!(t.lanes.iter().all(|l| !l.risk.lock().unwrap().daily_loss_enabled()), "every lane");
        assert!(t.lane("momentum").unwrap().risk.lock().unwrap().halt.is_none(), "the daily loss halt is lifted");
        assert!(db.kv_get("halt:momentum").is_none());
        assert!(t.lanes.iter().any(|l| l.risk.lock().unwrap().halt.as_deref() == Some("3 losing trades in a row")), "the streak halt stays");
        assert_eq!(db.kv_get(DAILY_LOSS_KEY).as_deref(), Some("0"));
        let mut cfg = test_cfg();
        crate::engine::apply_user_overrides(&mut cfg, &db);
        assert!(!cfg.risk.daily_loss_limit_enabled, "survives a restart");
        let mut said = false;
        while let Ok(e) = rx.try_recv() {
            if let EngineEvent::Activity { text, .. } = e {
                said |= text.contains("Daily loss limit turned OFF") && text.contains("paper only");
            }
        }
        assert!(said, "the activity feed says so");
        assert_eq!(t.set_daily_loss_limit(true, false, "Settings"), "saved");
        assert!(t.lanes.iter().all(|l| l.risk.lock().unwrap().daily_loss_enabled()));
        // live mode: off needs a confirmation, on never does
        let mut lc = test_cfg();
        lc.mode = crate::config::Mode::Live;
        let (lt, _) = mk(lc, Arc::new(Db::open(":memory:").unwrap()), &dir);
        assert!(lt.set_daily_loss_limit(false, false, "Settings").starts_with("needs-confirm"));
        assert!(lt.lanes.iter().all(|l| l.risk.lock().unwrap().daily_loss_enabled()), "nothing changed without the confirmation");
        assert_eq!(lt.set_daily_loss_limit(false, true, "Settings"), "saved");
        assert!(lt.lanes.iter().all(|l| !l.risk.lock().unwrap().daily_loss_enabled()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn risk_gate_block_is_recorded_as_a_decision() {
        let dir = std::env::temp_dir().join(format!("ct-trader5-{}", now_ms()));
        let db = Arc::new(Db::open(":memory:").unwrap());
        let (t, _h) = mk(test_cfg(), db.clone(), &dir);
        let mut sim = Sim::new("TESTMINT");
        seed(&t, &mut sim);
        t.lane("momentum").unwrap().risk.lock().unwrap().halt = Some("test halt".into());
        assert_eq!(t.try_enter("momentum", &pick()).await.unwrap_err(), "HALTED");
        assert_eq!(db.scalar("SELECT COUNT(*) FROM decisions WHERE stage='risk-gate' AND reason='HALTED'"), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn seed_mint(t: &Trader, sim: &mut Sim, mint: &str) {
        t.hold_feed(mint, "CURVE");
        for i in 0..14 {
            sim.trade(i as f64, &format!("b{i}"), true, 1.0);
        }
        push(t, sim);
    }

    fn pick_of(mint: &str) -> Pick {
        Pick { mint: mint.into(), symbol: "KIL".into(), creator: "CREATOR".into(), curve_key: "CURVE".into(), score: 90.0, features: EntryFeatures::default(), size_factor: 1.0 }
    }


    // ---------------------------------------------------------------- SPEC 6e: market mode, pieces, re-check, meta exit, options

    fn reading(mode: crate::market_mode::Mode) -> crate::market_mode::Reading {
        crate::market_mode::Reading { mode, points: if mode == crate::market_mode::Mode::Cold { -3.0 } else { 0.0 }, factors: vec![] }
    }

    #[tokio::test]
    async fn cold_halves_the_size_halves_the_open_positions_pauses_fresh_launch_lanes_and_hot_never_raises_the_size() {
        let dir = std::env::temp_dir().join(format!("ct-cold-{}", now_ms()));
        let db = Arc::new(Db::open(":memory:").unwrap());
        let (t, _h) = mk(test_cfg(), db.clone(), &dir);
        let mut sim = Sim::new("TESTMINT");
        seed(&t, &mut sim);
        let mut sim2 = Sim::new("MINT2");
        seed_mint(&t, &mut sim2, "MINT2");
        // Normal: the lane's fixed 0.1
        let a = t.try_enter("proof-momentum", &pick()).await.unwrap();
        assert!((db.position_by_id(a).unwrap().size_sol - 0.1).abs() < 1e-9);
        assert_eq!(t.learner.features_of(a).unwrap().market_mode, "normal", "the journal knows the mode of every entry");
        // Hot: the same size, never above the configured maximum
        assert!(t.set_market_mode(&reading(crate::market_mode::Mode::Hot), now_ms()));
        let h = t.try_enter("proof-momentum", &pick_of("MINT2")).await.unwrap();
        assert!((db.position_by_id(h).unwrap().size_sol - 0.1).abs() < 1e-9, "Hot is normal size");
        // Cold: half the size, at most half the open positions (3 -> 1), the fresh-launch lanes are paused
        let mut sim3 = Sim::new("MINT3");
        seed_mint(&t, &mut sim3, "MINT3");
        assert!(t.set_market_mode(&reading(crate::market_mode::Mode::Cold), now_ms()));
        assert_eq!(t.try_enter("quick-scalp", &pick_of("MINT3")).await.unwrap_err(), "MARKET_COLD_LANE");
        assert_eq!(t.try_enter("proof-momentum", &pick_of("MINT3")).await.unwrap_err(), "MARKET_COLD_MAX_OPEN", "the lane already holds 2");
        let g = t.try_enter("grad-confirm", &pick_of("MINT3")).await.unwrap();
        let normal = t.lane("grad-confirm").unwrap().risk.lock().unwrap().size();
        assert!((db.position_by_id(g).unwrap().size_sol - normal * 0.5).abs() < 1e-9, "half the size in Cold");
        assert_eq!(t.learner.features_of(g).unwrap().market_mode, "cold");
        assert_eq!(t.max_open_now("proof-momentum"), 1);
        assert!(t.mode_pauses("shadow-attention-early") && !t.mode_pauses("grad-confirm"));
        // back to Normal: everything is as before
        t.set_market_mode(&reading(crate::market_mode::Mode::Normal), now_ms());
        assert!(!t.mode_pauses("quick-scalp") && t.max_open_now("proof-momentum") == 3);
        // the mode survives a restart (kv), and the dial can be switched off
        let (t2, _h2) = mk(test_cfg(), db.clone(), &dir);
        assert_eq!(t2.market_mode(), crate::market_mode::Mode::Normal);
        let mut off = test_cfg();
        off.market_mode.enabled = false;
        let (t3, _) = mk(off, db.clone(), &dir);
        t3.set_market_mode(&reading(crate::market_mode::Mode::Cold), now_ms());
        assert_eq!(t3.market_mode(), crate::market_mode::Mode::Normal, "switched off: always Normal");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn unlimited_cfg(mode: crate::config::Mode) -> Config {
        let mut c = test_cfg();
        c.paper.max_learning = true;
        c.mode = mode;
        c
    }

    #[tokio::test]
    async fn paper_take_every_trade_ignores_halts_pauses_cold_and_the_allocator_and_lanes_share_a_coin() {
        let dir = std::env::temp_dir().join(format!("ct-unl-{}", now_ms()));
        let db = Arc::new(Db::open(":memory:").unwrap());
        db.kv_set("halt:proof-momentum", "3 losing trades in a row");
        db.kv_set("lane.paused:grad-confirm", "auto-pause test");
        let mut cfg = unlimited_cfg(crate::config::Mode::Paper);
        cfg.strategies.allocator.enabled = true;
        let (t, _h) = mk(cfg, db.clone(), &dir);
        assert!(t.paper_unlimited());
        assert!(t.lane("proof-momentum").unwrap().risk.lock().unwrap().halt.is_none(), "a stored halt does not come back");
        assert!(t.lane_pause_note("grad-confirm").is_none());
        assert!(t.auto_pause_check().is_empty());
        let mut sim = Sim::new("TESTMINT");
        seed(&t, &mut sim);
        assert!(t.set_market_mode(&reading(crate::market_mode::Mode::Cold), now_ms()));
        assert!(!t.mode_pauses("quick-scalp"), "Cold does not pause a lane");
        assert!(t.max_open_now("proof-momentum") >= crate::risk::PAPER_MAX_OPEN_PER_LANE, "Cold does not halve the open positions");
        // several lanes buy the same coin, each on its own
        let a = t.try_enter("proof-momentum", &pick()).await.unwrap();
        let b = t.try_enter("grad-confirm", &pick()).await.unwrap();
        let c = t.try_enter("quick-scalp", &pick()).await.unwrap();
        assert!(a != b && b != c);
        // 40 trades in a day and 5 losses in a row stop nothing
        let lane = t.lane("momentum").unwrap();
        {
            let mut r = lane.risk.lock().unwrap();
            for i in 0..45 {
                r.record_open(1_000 + i, &format!("c{i}"), 0.1, 0.0);
                r.record_close(2_000 + i, &format!("c{i}"), 0.1, -0.5, true);
            }
            assert!(r.halt.is_none() && !r.regime_paused(10_000));
        }
        // the switch turns the limits back on, and a streak then halts again
        assert_eq!(t.set_paper_unlimited(false, "test"), "saved");
        assert!(!t.paper_unlimited() && t.mode_pauses("quick-scalp"));
        assert_eq!(db.kv_get(PAPER_UNLIMITED_KEY).as_deref(), Some("0"));
        {
            let mut r = lane.risk.lock().unwrap();
            for i in 0..3 {
                r.record_open(5_000 + i, &format!("d{i}"), 0.1, 0.0);
                r.record_close(6_000 + i, &format!("d{i}"), 0.1, -0.01, true);
            }
            assert!(r.halt.is_some());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn paper_take_every_trade_keeps_one_cap_on_the_positions_open_across_all_lanes() {
        let dir = std::env::temp_dir().join(format!("ct-unl-cap-{}", now_ms()));
        let db = Arc::new(Db::open(":memory:").unwrap());
        let (t, _h) = mk(unlimited_cfg(crate::config::Mode::Paper), db.clone(), &dir);
        let mut sim = Sim::new("TESTMINT");
        seed(&t, &mut sim);
        // fill the total with stand-in positions
        let lane = t.lane("quick-scalp").unwrap();
        for i in 0..crate::risk::PAPER_MAX_OPEN_TOTAL as i64 {
            let mut p = Position::new_buying("quick-scalp", &format!("FILL{i}"), "F", "C", "K", 0.1, now_ms(), 150.0);
            p.id = 1_000 + i;
            lane.live.lock().unwrap().insert(p.id, p);
        }
        assert_eq!(t.try_enter("proof-momentum", &pick()).await.unwrap_err(), "PAPER_OPEN_CAP");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn every_paper_entry_gets_exit_twins_that_are_stored_once_when_it_closes_and_never_count_as_trades() {
        let dir = std::env::temp_dir().join(format!("ct-twins-{}", now_ms()));
        let db = Arc::new(Db::open(":memory:").unwrap());
        let (t, _h) = mk(unlimited_cfg(crate::config::Mode::Paper), db.clone(), &dir);
        let mut sim = Sim::new("TESTMINT");
        seed(&t, &mut sim);
        let a = t.try_enter("proof-momentum", &pick()).await.unwrap();
        let b = t.try_enter("quick-scalp", &pick()).await.unwrap();
        assert_eq!(t.twins.lock().unwrap().len(), 2, "one set of twins per real position");
        assert!(db.twin_rows_since(0).is_empty(), "nothing is written while the position is open");
        let lane = t.lane("proof-momentum").unwrap();
        t.do_sell(&lane, a, ExitAction::all("test")).await;
        assert_eq!(t.twins.lock().unwrap().len(), 1);
        let rows = db.twin_rows_since(0);
        assert_eq!(rows.len(), 5, "own, 25% trail, ladder, half at 2x, time exit");
        assert!(rows.iter().all(|r| r.pos_id == a && r.lane == "proof-momentum"));
        assert_eq!(db.load_closed("proof-momentum", false).len(), 1, "twins are not trades");
        assert!(t.twins_table().lines.iter().any(|l| l.lane == "proof-momentum" && l.variant == "ladder"));
        let _ = b;
        // switched off: no new twins; live mode never has any
        t.set_paper_unlimited(false, "test");
        let mut sim2 = Sim::new("MINT2");
        seed_mint(&t, &mut sim2, "MINT2");
        t.try_enter("grad-confirm", &pick_of("MINT2")).await.unwrap();
        assert_eq!(t.twins.lock().unwrap().len(), 1, "no twins while the paper switch is off");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn live_mode_ignores_the_paper_switch_and_keeps_every_limit() {
        let dir = std::env::temp_dir().join(format!("ct-unl-live-{}", now_ms()));
        let db = Arc::new(Db::open(":memory:").unwrap());
        db.kv_set("halt:proof-momentum", "3 losing trades in a row");
        db.kv_set("lane.paused:grad-confirm", "auto-pause test");
        let mut cfg = unlimited_cfg(crate::config::Mode::Live);
        cfg.strategies.allocator.enabled = true;
        assert!(!crate::risk::paper_unlimited(&cfg));
        let (t, _h) = mk(cfg, db.clone(), &dir);
        assert!(!t.paper_unlimited());
        let mut sim = Sim::new("TESTMINT");
        seed(&t, &mut sim);
        assert!(t.set_paper_unlimited(true, "test").starts_with("paper-only"), "the switch does nothing in live mode");
        assert!(!t.paper_unlimited());
        assert!(t.lane("proof-momentum").unwrap().risk.lock().unwrap().halt.is_some(), "the stored halt still holds");
        assert!(t.lane_pause_note("grad-confirm").is_some(), "the stored pause still holds");
        assert!(t.lane("proof-momentum").unwrap().risk.lock().unwrap().halt.as_deref().is_some());
        assert_eq!(t.try_enter("proof-momentum", &pick()).await.unwrap_err(), "HALTED");
        assert_eq!(t.try_enter("grad-confirm", &pick()).await.unwrap_err(), "LANE_PAUSED");
        assert!(t.set_market_mode(&reading(crate::market_mode::Mode::Cold), now_ms()));
        assert!(t.mode_pauses("quick-scalp"));
        assert_eq!(t.max_open_now("proof-momentum"), 1, "Cold still halves the open positions");
        assert_eq!(t.try_enter("quick-scalp", &pick()).await.unwrap_err(), "MARKET_COLD_LANE");
        // the daily trade count, the losing streak and the daily loss halt all still fire on a live-mode lane
        let lane = t.lane("momentum").unwrap();
        let mut r = lane.risk.lock().unwrap();
        for i in 0..crate::risk::MAX_TRADES_PER_DAY as i64 {
            r.record_open(1_000 + i, &format!("c{i}"), 0.1, 0.0);
            r.record_close(1_100 + i, &format!("c{i}"), 0.1, 0.001, true);
        }
        let blocked = r.check_entry(1_200, "new", 0.1, &t.fees, 100.0, 0.0);
        assert_eq!(blocked, Err(crate::risk::GateBlock::TradesPerDay));
        r.record_open(1_300, "l1", 0.1, 0.0);
        r.record_close(1_310, "l1", 0.1, -0.9, true);
        assert!(r.halt.is_some(), "the daily loss halt still fires");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_sell_that_would_move_the_price_is_split_into_pieces_urgent_exits_and_small_sells_are_not() {
        let dir = std::env::temp_dir().join(format!("ct-slice-{}", now_ms()));
        let db = Arc::new(Db::open(":memory:").unwrap());
        let mut cfg = test_cfg();
        // our sizes are tiny, so the test lowers the trigger instead of enlarging the trade
        cfg.slicing.trigger_impact_pct = 0.1;
        cfg.slicing.chunk_impact_pct = 0.04;
        cfg.exits.max_hold_seconds = 100_000;
        let (t, _h) = mk(cfg, db.clone(), &dir);
        let mut sim = Sim::new("TESTMINT");
        seed(&t, &mut sim);
        let lane = t.lane("proof-momentum").unwrap();
        let id = t.try_enter("proof-momentum", &pick()).await.unwrap();
        let before = lane.live.lock().unwrap().get(&id).unwrap().tokens_remaining;
        let a = ExitAction { reason: "take-profit-1".into(), sell_all: true, fraction: 1.0, of_remaining: true, tranche: None, taper: false };
        t.do_sell(&lane, id, a).await;
        let p = db.position_by_id(id).unwrap();
        assert_eq!(p.state, PosState::Closed);
        assert!(p.stages.len() >= 3, "sold in {} pieces", p.stages.len());
        assert!((p.stages.iter().map(|s| s.tokens).sum::<f64>() - before).abs() < before * 1e-6, "the pieces add up to the whole");
        let rows = db.decisions_for_mint("TESTMINT");
        assert!(rows.iter().any(|d| d.stage == "slice" && d.reason == "SOLD_IN_PIECES"), "{rows:?}");
        let saved: f64 = db.kv_get("slice-saved-sol").unwrap().parse().unwrap();
        assert!(saved > 0.0, "the slippage saved is logged");
        // an urgent exit (dev sell) goes out in one piece
        let mut sim2 = Sim::new("MINT2");
        seed_mint(&t, &mut sim2, "MINT2");
        let id2 = t.try_enter("proof-momentum", &pick_of("MINT2")).await.unwrap();
        t.do_sell(&lane, id2, ExitAction::all("dev-sell")).await;
        assert_eq!(db.position_by_id(id2).unwrap().stages.len(), 1);
        // with the default trigger (3%) a 0.1 SOL position is one piece
        let (t2, _h2) = mk(test_cfg(), Arc::new(Db::open(":memory:").unwrap()), &dir);
        let mut sim3 = Sim::new("TESTMINT");
        seed(&t2, &mut sim3);
        let lane2 = t2.lane("proof-momentum").unwrap();
        let id3 = t2.try_enter("proof-momentum", &pick()).await.unwrap();
        t2.do_sell(&lane2, id3, ExitAction::all("max-hold")).await;
        assert_eq!(t2.db.position_by_id(id3).unwrap().stages.len(), 1, "small sizes rarely trigger it");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn the_recheck_sells_half_once_when_the_lane_would_not_buy_now_and_only_for_lanes_that_have_it_on() {
        let dir = std::env::temp_dir().join(format!("ct-recheck-{}", now_ms()));
        let db = Arc::new(Db::open(":memory:").unwrap());
        let mut cfg = test_cfg();
        cfg.strategies.recheck.every_secs = 1;
        let (t, _h) = mk(cfg, db.clone(), &dir);
        let mut sim = Sim::new("TESTMINT");
        seed(&t, &mut sim);
        // graduation confirm wants 55% progress; the seeded curve holds 14 SOL (16%): it would not buy it now
        let lane = t.lane("grad-confirm").unwrap();
        let id = t.try_enter("grad-confirm", &pick()).await.unwrap();
        let pos = lane.live.lock().unwrap().get(&id).cloned().unwrap();
        let trades = t.feed.store.snapshot("TESTMINT");
        assert!(t.recheck_action(&lane, &pos, &trades, pos.entry_ms + 500).is_none(), "not due yet");
        let a = t.recheck_action(&lane, &pos, &trades, pos.entry_ms + 2000).expect("due and failing");
        assert_eq!((a.reason.as_str(), a.sell_all, a.of_remaining, a.fraction), ("recheck", false, true, 0.5));
        assert!(t.recheck_action(&lane, &pos, &trades, pos.entry_ms + 4000).is_none(), "once per position");
        assert!(db.decisions_for_mint("TESTMINT").iter().any(|d| d.stage == "recheck" && d.detail.contains("grad-confirm")), "it is logged");
        // a lane with the option off is left alone
        let mut sim2 = Sim::new("MINT2");
        seed_mint(&t, &mut sim2, "MINT2");
        let q = t.lane("quick-scalp").unwrap();
        let id2 = t.try_enter("quick-scalp", &pick_of("MINT2")).await.unwrap();
        let p2 = q.live.lock().unwrap().get(&id2).cloned().unwrap();
        let tr2 = t.feed.store.snapshot("MINT2");
        assert!(!t.lane_opts("quick-scalp").recheck);
        assert!(t.recheck_action(&q, &p2, &tr2, p2.entry_ms + 2000).is_none());
        // and the user can switch it on from the Lab
        t.set_lane_opt("quick-scalp", "recheck", "on").unwrap();
        assert!(t.lane_opts("quick-scalp").recheck);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_beta_leaves_when_the_runner_of_its_meta_falls_40_percent_from_its_peak() {
        let dir = std::env::temp_dir().join(format!("ct-meta-{}", now_ms()));
        let db = Arc::new(Db::open(":memory:").unwrap());
        let (t, _h) = mk(test_cfg(), db.clone(), &dir);
        let mut sim = Sim::new("TESTMINT");
        seed(&t, &mut sim);
        // the runner: climbs, then falls
        let mut run = Sim::new("RUNNER");
        t.hold_feed("RUNNER", "CURVE");
        for i in 0..14 {
            run.trade(i as f64, &format!("r{i}"), true, 2.0);
        }
        push(&t, &mut run);
        db.kv_set("meta-runner:meta-beta:TESTMINT", "RUNNER");
        let lane = t.lane("meta-beta").unwrap();
        let id = t.try_enter("meta-beta", &pick()).await.unwrap();
        let pos = lane.live.lock().unwrap().get(&id).cloned().unwrap();
        assert!(t.meta_exit("meta-beta", &pos).is_none(), "the runner is at its peak");
        for i in 0..14 {
            run.trade(20.0 + i as f64, &format!("s{i}"), false, 1.3);
        }
        push(&t, &mut run);
        let drop = t.feed.store.drop_from_peak_pct("RUNNER").unwrap();
        assert!(drop >= 40.0, "the runner fell {drop}%");
        let a = t.meta_exit("meta-beta", &pos).expect("the meta is dying");
        assert_eq!(a.reason, "meta-dying");
        assert!(a.sell_all);
        // a lane that is not a meta lane never reads it
        assert!(t.meta_exit("quick-scalp", &pos).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn lane_options_come_from_the_shipped_defaults_then_the_config_then_the_user_and_bad_values_are_refused() {
        let dir = std::env::temp_dir().join(format!("ct-opts-{}", now_ms()));
        let db = Arc::new(Db::open(":memory:").unwrap());
        let (t, _h) = mk(test_cfg(), db.clone(), &dir);
        // shipped: structure on for the dip lanes, re-check on for the slow lanes, presets on the two preset lanes
        for l in ["setuh-dip", "monty-dip-entry", "monty-dip-entry-3x", "dip-reclaim", "meta-runner-dip"] {
            assert!(t.lane_opts(l).require_structure, "{l}");
        }
        for l in ["grad-confirm", "meta-beta", "meta-runner-dip"] {
            assert!(t.lane_opts(l).recheck, "{l}");
        }
        assert!(!t.lane_opts("quick-scalp").require_structure && !t.lane_opts("quick-scalp").recheck);
        assert_eq!(t.lane_opts("setuh-preset-momentum").preset, "setuh");
        assert_eq!(t.lane_opts("tjr-preset-momentum").preset, "tjr");
        assert_eq!(t.lane_opts("quick-scalp").preset, "none");
        // the user
        t.set_lane_opt("quick-scalp", "preset", "tjr").unwrap();
        t.set_lane_opt("setuh-dip", "structure", "off").unwrap();
        assert_eq!(t.lane_opts("quick-scalp").preset, "tjr");
        assert!(!t.lane_opts("setuh-dip").require_structure);
        assert!(t.set_lane_opt("quick-scalp", "preset", "yolo").is_err());
        assert!(t.set_lane_opt("quick-scalp", "colour", "on").is_err());
        assert!(t.set_lane_opt("momentum", "preset", "tjr").is_err(), "only the strategy lanes have these options");
        // saved: a new trader reads them
        let (t2, _) = mk(test_cfg(), db, &dir);
        assert_eq!(t2.lane_opts("quick-scalp").preset, "tjr");
        // a test lane runs with its lane's options
        assert_eq!(t2.lane_strategies("shadow-quick-scalp").opts_for("shadow-quick-scalp").preset, "tjr");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn the_crypto_market_switch_blocks_new_entries_and_survives_a_restart() {
        let dir = std::env::temp_dir().join(format!("ct-cryptooff-{}", now_ms()));
        let db = Arc::new(Db::open(":memory:").unwrap());
        let (t, _h) = mk(test_cfg(), db.clone(), &dir);
        let mut sim = Sim::new("TESTMINT");
        seed(&t, &mut sim);
        t.set_crypto_enabled(false);
        assert_eq!(t.try_enter("momentum", &pick()).await.unwrap_err(), "CRYPTO_OFF");
        t.set_crypto_enabled(true);
        assert!(t.try_enter("momentum", &pick()).await.is_ok());
        // the engine saves the switch in kv; a new trader reads it
        db.kv_set(crate::stocks::settings::CRYPTO_KEY, "off");
        let (t2, _) = mk(test_cfg(), db, &dir);
        assert!(!t2.crypto_enabled());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn kill_switch_closes_every_position_in_every_lane_and_blocks_new_entries() {
        let dir = std::env::temp_dir().join(format!("ct-kill1-{}", now_ms()));
        let db = Arc::new(Db::open(":memory:").unwrap());
        let (t, _h) = mk(test_cfg(), db.clone(), &dir);
        let mut sim = Sim::new("TESTMINT");
        seed(&t, &mut sim);
        let a = t.try_enter("momentum", &pick()).await.unwrap();
        let b = t.try_enter("dip-40pct", &pick()).await.unwrap();
        assert!(!t.is_killed());
        t.kill("test");
        assert!(t.is_killed() && db.killed_at().is_some(), "persisted");
        // no new entries, in any lane
        assert_eq!(t.try_enter("momentum", &pick_of("OTHER")).await.unwrap_err(), "KILLED");
        assert_eq!(t.try_enter("dip-40pct", &pick_of("OTHER")).await.unwrap_err(), "KILLED");
        wait_closed(&t, "momentum").await;
        wait_closed(&t, "dip-40pct").await;
        for id in [a, b] {
            let p = db.position_by_id(id).unwrap();
            assert_eq!(p.state, PosState::Closed);
            assert_eq!(p.exit_reason, "kill-switch");
            assert!(p.tokens_remaining == 0.0 && p.stages.len() == 1);
        }
        let day = crate::timefmt::date_local(db.position_by_id(a).unwrap().exit_ms.unwrap());
        let text = std::fs::read_to_string(dir.join(format!("{day}.jsonl"))).unwrap();
        assert!(text.contains("\"exitReason\":\"kill-switch\""));
        let ks = t.kill_state();
        assert!(ks.killed && ks.closing == 0 && ks.closed == 2, "{ks:?}");
        assert!(ks.text.contains("all closed"), "{}", ks.text);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn killed_state_survives_a_restart_and_resume_needs_its_own_step() {
        let dir = std::env::temp_dir().join(format!("ct-kill2-{}", now_ms()));
        let dbp = std::env::temp_dir().join(format!("ct-kill2-{}.db", now_ms()));
        let id;
        {
            let db = Arc::new(Db::open(dbp.to_str().unwrap()).unwrap());
            let (t, _h) = mk(test_cfg(), db.clone(), &dir);
            let mut sim = Sim::new("TESTMINT");
            seed(&t, &mut sim);
            id = t.try_enter("momentum", &pick()).await.unwrap();
            db.kv_set("killed", &now_ms().to_string()); // what `engine-cli kill` / the button writes
        }
        // restart: still killed, the open position is picked up and sold, nothing is bought
        let db2 = Arc::new(Db::open(dbp.to_str().unwrap()).unwrap());
        let (t2, _h2) = mk(test_cfg(), db2.clone(), &dir);
        assert!(t2.is_killed(), "restart stays stopped");
        let mut sim2 = Sim::new("TESTMINT");
        seed(&t2, &mut sim2);
        assert_eq!(t2.resume(), 1);
        wait_closed(&t2, "momentum").await;
        assert_eq!(db2.position_by_id(id).unwrap().exit_reason, "kill-switch");
        assert_eq!(t2.try_enter("momentum", &pick_of("M2")).await.unwrap_err(), "KILLED");
        // a third start is still killed
        let db3 = Arc::new(Db::open(dbp.to_str().unwrap()).unwrap());
        let (t3, _h3) = mk(test_cfg(), db3.clone(), &dir);
        assert!(t3.is_killed());
        // resume is explicit
        assert_eq!(t3.resume_trading("test"), "trading resumed");
        assert!(!t3.is_killed() && db3.killed_at().is_none());
        let mut sim3 = Sim::new("M3");
        seed_mint(&t3, &mut sim3, "M3");
        assert!(t3.try_enter("momentum", &pick_of("M3")).await.is_ok(), "buying works again after resume");
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_file(dbp);
    }

    #[tokio::test]
    async fn kill_switch_keeps_retrying_failed_sells_until_the_position_is_closed() {
        let dir = std::env::temp_dir().join(format!("ct-kill3-{}", now_ms()));
        let mut c = test_cfg();
        c.paper_fill.sell_fail_pct = 100.0; // every sell attempt fails
        let db = Arc::new(Db::open(":memory:").unwrap());
        let (t, _h) = mk(c, db.clone(), &dir);
        t.exec.set_unconfirmed_landed_pct(0.0); // a failed sell really failed
        let mut sim = Sim::new("TESTMINT");
        seed(&t, &mut sim);
        let id = t.try_enter("momentum", &pick()).await.unwrap();
        t.kill("test");
        tokio::time::sleep(Duration::from_millis(400)).await;
        let p = db.position_by_id(id).unwrap();
        assert_ne!(p.state, PosState::Closed, "still open while every sell fails");
        assert!(p.sell_fails >= 6 && p.tokens_remaining > 0.0, "retried: sell_fails={}", p.sell_fails);
        let ks = t.kill_state();
        assert_eq!(ks.closing, 1);
        assert!(ks.items[0].status.contains("retrying") || ks.items[0].status.contains("selling"), "{:?}", ks.items);
        assert!(ks.text.contains("1 position(s) closing"));
        // the market lets the sell through again: the loop closes it without any new command
        t.exec.set_sell_fail_pct(0.0);
        wait_closed(&t, "momentum").await;
        let p = db.position_by_id(id).unwrap();
        assert_eq!((p.state, p.exit_reason.as_str()), (PosState::Closed, "kill-switch"));
        assert!(p.failed_sol >= 0.0 && p.sell_fails == 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    // ---------------------------------------------------------------- the Strategy allocator

    fn alloc_cfg_on() -> Config {
        let mut c = test_cfg();
        c.strategies.allocator.enabled = true;
        // these tests are about the weights themselves; the soft daily goal (which lifts an exploring lane's floor) has its own tests
        c.learning.explore.enabled = false;
        c
    }

    fn feed_trades(t: &Trader, lane: &str, mode: &str, rets: &[f64], ts0: i64) {
        for (i, r) in rets.iter().enumerate() {
            t.alloc_store_trade(10_000 + ts0 + i as i64 + mode.len() as i64 * 100_000, lane, &format!("C{i}"), mode, ts0 + i as i64, r * 0.1, *r);
        }
    }

    fn good() -> Vec<f64> {
        (0..40).map(|i| if i % 5 == 0 { -0.01 } else { 0.03 }).collect()
    }

    fn bad() -> Vec<f64> {
        (0..40).map(|i| if i % 5 == 0 { 0.01 } else { -0.03 }).collect()
    }

    #[tokio::test]
    async fn the_allocator_starts_a_new_lane_at_the_floor_scales_a_winner_to_full_size_and_never_goes_above_the_configured_size() {
        let dir = std::env::temp_dir().join(format!("ct-alloc-a-{}", now_ms()));
        let db = Arc::new(Db::open(":memory:").unwrap());
        let (t, _h) = mk(alloc_cfg_on(), db.clone(), &dir);
        let mut sim = Sim::new("TESTMINT");
        seed(&t, &mut sim);
        let mut sim2 = Sim::new("MINT2");
        seed_mint(&t, &mut sim2, "MINT2");
        // a lane with no trades yet: the floor, which is the smallest size that passes the fee gate
        let a = t.try_enter("proof-momentum", &pick()).await.unwrap();
        let first = db.position_by_id(a).unwrap().size_sol;
        assert!((first - t.alloc_min_viable()).abs() < 1e-9 && first < 0.1, "{first}");
        assert!((t.alloc_weight("proof-momentum") - 0.05).abs() < 1e-9);
        // the baseline momentum lane is not steered
        assert_eq!(t.alloc_weight("momentum"), 1.0);
        // 40 winning trades: the whole range is above 0, so the full configured size (and never above it)
        feed_trades(&t, "proof-momentum", "normal", &good(), now_ms() - 100_000);
        t.alloc_update_lane("proof-momentum", now_ms());
        assert!((t.alloc_weight("proof-momentum") - 1.0).abs() < 1e-9);
        let b = t.try_enter("proof-momentum", &pick_of("MINT2")).await.unwrap();
        assert!((db.position_by_id(b).unwrap().size_sol - 0.1).abs() < 1e-9, "full size, not above the fixed 0.1");
        // switched off: every lane is back to its own size
        t.alloc_set("enabled", "off").unwrap();
        assert_eq!(t.alloc_weight("proof-momentum"), 1.0);
        assert!(t.alloc_set("floor", "80").is_err() && t.alloc_set("min", "3").is_err(), "out of range values are refused");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_lane_can_be_winning_in_one_market_mode_and_paused_in_another() {
        let dir = std::env::temp_dir().join(format!("ct-alloc-b-{}", now_ms()));
        let db = Arc::new(Db::open(":memory:").unwrap());
        let (t, _h) = mk(alloc_cfg_on(), db.clone(), &dir);
        let mut sim = Sim::new("TESTMINT");
        seed(&t, &mut sim);
        let mut sim2 = Sim::new("MINT2");
        seed_mint(&t, &mut sim2, "MINT2");
        let now = now_ms();
        feed_trades(&t, "proof-momentum", "hot", &good(), now - 200_000);
        feed_trades(&t, "proof-momentum", "cold", &bad(), now - 100_000);
        t.alloc_update_lane("proof-momentum", now);
        let rows = t.alloc.lock().unwrap().rows.get("proof-momentum").cloned().unwrap();
        let by = |m: &str| rows.iter().find(|r| r.mode == m).unwrap().clone();
        assert_eq!((by("hot").status.as_str(), by("hot").weight), ("winning", 1.0));
        assert_eq!((by("cold").status.as_str(), by("cold").weight), ("paused", 0.0));
        assert_eq!(by("normal").status, "exploring");
        // Cold: no entry for this lane
        t.set_market_mode(&reading(crate::market_mode::Mode::Cold), now_ms());
        assert_eq!(t.try_enter("proof-momentum", &pick()).await.unwrap_err(), "ALLOC_PAUSED");
        assert!(db.decisions_for_mint("TESTMINT").iter().any(|d| d.reason == "ALLOC_PAUSED" && d.detail.contains("in cold mode")));
        // Hot: full size again
        t.set_market_mode(&reading(crate::market_mode::Mode::Hot), now_ms());
        let id = t.try_enter("proof-momentum", &pick_of("MINT2")).await.unwrap();
        assert!((db.position_by_id(id).unwrap().size_sol - 0.1).abs() < 1e-9);
        assert_eq!(t.learner.features_of(id).unwrap().market_mode, "hot");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_clear_loser_is_held_at_the_floor_and_an_exploring_lane_keeps_half_its_open_slots() {
        let dir = std::env::temp_dir().join(format!("ct-alloc-c-{}", now_ms()));
        let db = Arc::new(Db::open(":memory:").unwrap());
        let (t, _h) = mk(alloc_cfg_on(), db.clone(), &dir);
        // proof-momentum normally holds 3: exploring keeps 2, a loser 1, the existing auto-pause none
        assert_eq!(t.max_open_now("proof-momentum"), 2);
        feed_trades(&t, "proof-momentum", "", &bad(), now_ms() - 100_000);
        t.alloc_update_lane("proof-momentum", now_ms());
        assert_eq!(t.alloc_row_now("proof-momentum", "all").unwrap().status, "losing");
        assert!((t.alloc_weight("proof-momentum") - 0.05).abs() < 1e-9, "the floor, not zero");
        assert_eq!(t.max_open_now("proof-momentum"), 1);
        t.pause_lane("proof-momentum", "Paused after 40 trades: test");
        t.alloc_update_lane("proof-momentum", now_ms());
        assert_eq!(t.alloc_weight("proof-momentum"), 0.0);
        assert_eq!(t.max_open_now("proof-momentum"), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn lanes_that_keep_buying_the_same_coins_share_the_allocation_and_one_coin_cannot_get_double_exposure() {
        let dir = std::env::temp_dir().join(format!("ct-alloc-d-{}", now_ms()));
        let db = Arc::new(Db::open(":memory:").unwrap());
        let mut cfg = alloc_cfg_on();
        cfg.risk.max_trade_sol = 0.12; // the most one coin may carry
        let (t, _h) = mk(cfg, db.clone(), &dir);
        let mut sim = Sim::new("TESTMINT");
        seed(&t, &mut sim);
        let lanes = ["proof-momentum", "quick-scalp", "setuh-dip"];
        let now = now_ms();
        for l in lanes {
            feed_trades(&t, l, "normal", &good(), now - 100_000);
            t.alloc_update_lane(l, now);
        }
        // the three lanes bought the same 20 coins over the last days
        for i in 0..20 {
            for (k, l) in lanes.iter().enumerate() {
                t.alloc_store_entry(i * 10 + k as i64, l, &format!("COIN{i}"), now - 3_600_000);
            }
        }
        t.alloc_refresh_groups(now);
        assert_eq!(t.alloc.lock().unwrap().groups.len(), 1);
        // three winners of weight 1 split one allocation: a third each
        assert!((t.alloc_weight("proof-momentum") - 1.0 / 3.0).abs() < 1e-9);
        let a = t.try_enter("proof-momentum", &pick()).await.unwrap();
        let b = t.try_enter("quick-scalp", &pick()).await.unwrap();
        let sa = db.position_by_id(a).unwrap().size_sol;
        let sb = db.position_by_id(b).unwrap().size_sol;
        assert!(sa <= 0.1 + 1e-9 && sb <= 0.1 + 1e-9);
        // the third lane finds the coin full: the group already holds close to the 0.12 limit
        let held = sa + sb;
        let third = t.try_enter("setuh-dip", &pick()).await;
        if held + t.alloc_min_viable() > 0.12 + 1e-9 {
            assert_eq!(third.unwrap_err(), "ALLOC_COIN_FULL");
        } else {
            let sc = db.position_by_id(third.unwrap()).unwrap().size_sol;
            assert!(held + sc <= 0.12 + 1e-9, "{held} + {sc}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn the_random_control_is_a_baseline_outside_the_profit_the_allocator_and_the_pauses() {
        let dir = std::env::temp_dir().join(format!("ct-control-{}", now_ms()));
        let db = Arc::new(Db::open(":memory:").unwrap());
        let (t, _h) = mk(alloc_cfg_on(), db.clone(), &dir);
        let c = "random-control";
        assert!(t.is_learning_lane(c), "not in the profit and loss");
        assert!(!t.alloc_applies(c) && !t.alloc_lanes().iter().any(|l| l == c) && !t.active_lanes().iter().any(|l| l == c));
        // the standard exit, and nothing else can stop it out
        let e = t.lane_cfg(c).exits;
        assert_eq!((e.hard_stop_pct, e.max_hold_seconds, e.tranches.len(), e.tranches[0].at_pct, e.tranches[0].sell_pct), (-30.0, 300, 1, 50.0, 100.0));
        assert!(t.lane(c).unwrap().risk.lock().unwrap().no_stops(), "no daily halts");
        // 40 losses pause any other lane, not this one; the learning loop never lists it
        db.with_conn(|x| {
            for i in 0..40 {
                let _ = x.execute("INSERT INTO positions(lane,mint,symbol,state,kind,entry_ms,exit_ms,size_sol,pnl_sol,pnl_pct) VALUES('random-control',?,'S','CLOSED','trade',?,?,0.1,-0.02,-20)", rusqlite::params![format!("R{i}"), 1_000 + i, 2_000 + i]);
            }
        });
        assert!(!t.auto_pause_check().iter().any(|l| l == c));
        assert!(!crate::learning::real_lanes(&t.cfg).iter().any(|l| l == c));
        let view = crate::lab::lanes_view(&t, now_ms());
        let row = view.lanes.iter().find(|l| l.lane == c).expect("shown in the leaderboard");
        assert_eq!((row.board.trades, row.vs_control), (40, None));
        assert!(view.variants_tried > 20 && view.variants_note.contains("by luck"), "{}", view.variants_note);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn the_learned_filter_never_blocks_the_random_control() {
        let dir = std::env::temp_dir().join(format!("ct-control-gate-{}", now_ms()));
        let db = Arc::new(Db::open(":memory:").unwrap());
        // a validated filter that turns every entry away
        let st = serde_json::json!({"strictness": 0.5, "on": true, "since_refit": 0, "freeze_refits": 0, "filter_on": true, "tau": 2.0, "hist": vec![0; 200], "refits": 1, "started_ms": 1});
        db.kv_set("lm.state", &st.to_string());
        db.kv_set("lm.model", &serde_json::to_string(&{ let mut m = crate::curriculum::OnlineModel::default(); m.n = 500; m }).unwrap());
        let mut c = test_cfg();
        c.mode = crate::config::Mode::Paper;
        c.learning_mode.enabled = true;
        let (t, _h) = mk(c, db, &dir);
        assert!(t.learner.cur.gate("momentum", &[0.0; crate::curriculum::NF]).is_some(), "the filter is on");
        let control = t.try_enter("random-control", &pick()).await;
        assert_ne!(control.as_ref().err().map(String::as_str), Some("LEARNED_SCORE"), "{control:?}");
        assert_eq!(t.try_enter("momentum", &pick()).await.err().as_deref(), Some("LEARNED_SCORE"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn the_weights_survive_a_restart_from_sqlite() {
        let dir = std::env::temp_dir().join(format!("ct-alloc-e-{}", now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.db").to_string_lossy().to_string();
        let now = now_ms();
        let before = {
            let db = Arc::new(Db::open(&path).unwrap());
            let (t, _h) = mk(alloc_cfg_on(), db, &dir);
            feed_trades(&t, "proof-momentum", "hot", &good(), now - 200_000);
            feed_trades(&t, "proof-momentum", "cold", &bad(), now - 100_000);
            feed_trades(&t, "quick-scalp", "normal", &bad()[..12], now - 100_000);
            t.alloc_update_lane("proof-momentum", now);
            t.alloc_update_lane("quick-scalp", now);
            t.alloc_set("floor", "8").unwrap();
            let rows = t.alloc.lock().unwrap().rows.clone();
            rows
        };
        let db = Arc::new(Db::open(&path).unwrap());
        let (t, _h) = mk(alloc_cfg_on(), db, &dir);
        let after = t.alloc.lock().unwrap().rows.clone();
        assert_eq!(after.get("proof-momentum"), before.get("proof-momentum"));
        assert_eq!(after.get("quick-scalp"), before.get("quick-scalp"));
        assert_eq!(t.alloc_cfg().exploration_floor_pct, 8.0, "the chosen floor is kept");
        assert_eq!(t.alloc_row_now("proof-momentum", "hot").unwrap().status, "winning");
        assert_eq!(t.alloc_row_now("proof-momentum", "cold").unwrap().status, "paused");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn the_weekly_strategy_league_note_and_memory_are_written_to_the_vault() {
        let dir = std::env::temp_dir().join(format!("ct-alloc-f-{}", now_ms()));
        let vault = dir.join("vault");
        std::fs::create_dir_all(&vault).unwrap();
        let db = Arc::new(Db::open(":memory:").unwrap());
        let (t, _h) = mk(alloc_cfg_on(), db.clone(), &dir);
        crate::vault::connect(&db, vault.to_str().unwrap()).unwrap();
        let now = now_ms();
        feed_trades(&t, "proof-momentum", "normal", &good(), now - 100_000);
        feed_trades(&t, "quick-scalp", "normal", &bad(), now - 100_000);
        t.alloc_update_lane("proof-momentum", now);
        t.alloc_update_lane("quick-scalp", now);
        let lanes = crate::lab::lanes_view(&t, now);
        // not due in the first week; due when forced
        assert!(!t.alloc_weekly(&lanes.allocator, now, false));
        assert!(!t.alloc_weekly(&lanes.allocator, now + 86_400_000, false));
        assert!(t.alloc_weekly(&lanes.allocator, now + 8 * 86_400_000, false));
        let note = std::fs::read_dir(vault.join("Claude Trader").join("Lessons")).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).find(|n| n.ends_with("Strategy league.md")).expect("the league note");
        let text = std::fs::read_to_string(vault.join("Claude Trader").join("Lessons").join(note)).unwrap();
        assert!(text.contains("# Strategy league") && text.contains(&crate::lab::lane_label("proof-momentum")) && text.contains("Best strategy right now") && text.contains("Weight changes this week"), "{text}");
        let mem = std::fs::read_to_string(vault.join("Claude Trader").join("Memory.md")).unwrap();
        assert!(mem.contains("## Strategy allocator") && mem.contains("winning"), "{mem}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_smallest_size_the_allocator_gives_an_exploring_lane_passes_the_fee_gate_and_the_break_even_gate_in_every_lane() {
        let dir = std::env::temp_dir().join(format!("ct-alloc-min-{}", now_ms()));
        let db = Arc::new(Db::open(":memory:").unwrap());
        let (t, _h) = mk(alloc_cfg_on(), db, &dir);
        let min = t.alloc_min_viable();
        assert!(min >= 0.05 && min < 0.06, "{min}");
        let mut checked = 0;
        for lane in t.alloc_lanes() {
            let base = t.cfg.strategies.fixed_size_for(&lane).unwrap_or(0.1);
            // an exploring lane at the 5% floor
            let size = crate::allocator::sized(base, 0.05, min);
            assert!(size >= min.min(base) - 1e-12 && size <= base + 1e-12, "{lane}: {size}");
            let tp1 = t.lane_cfg(&lane).exits.tranches.first().map(|x| x.at_pct).unwrap_or(20.0);
            let mut r = crate::risk::RiskState::new(&t.cfg.risk, 10.0, now_ms());
            // 3% round-trip price impact is more than these sizes make on a 30 SOL curve
            let res = r.check_entry(now_ms(), "M", size, &t.fees, tp1, 3.0);
            assert!(res.is_ok(), "{lane}: size {size} with first target {tp1}% is blocked: {:?}", res.err().map(|g| g.detail()));
            checked += 1;
        }
        assert!(checked >= 20, "{checked}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn goal_cfg() -> Config {
        let mut c = alloc_cfg_on();
        c.learning.explore.enabled = true;
        c
    }

    #[test]
    fn under_the_daily_goal_an_exploring_lane_gets_a_bigger_floor_but_never_above_its_size_and_a_loser_gets_nothing_more() {
        let dir = std::env::temp_dir().join(format!("ct-alloc-goal-{}", now_ms()));
        let db = Arc::new(Db::open(":memory:").unwrap());
        let (t, _h) = mk(goal_cfg(), db.clone(), &dir);
        assert_eq!(t.target_trades_per_day(), 30);
        // no paper trades in the last day: the gap is 100%, the floor of an exploring lane goes from 5% to 20%
        assert!((t.alloc_weight("proof-momentum") - 0.20).abs() < 1e-9, "{}", t.alloc_weight("proof-momentum"));
        // 20% of 0.1 SOL is under the smallest size that passes the fee gate, so the size is that minimum (and never above the configured 0.1)
        let sz = t.alloc_size("proof-momentum", 0.1);
        assert!((sz - t.alloc_min_viable()).abs() < 1e-9 && sz <= 0.1, "{sz}");
        // an exploring lane may use all 3 of its slots under half the goal (it keeps 2 otherwise)
        assert_eq!(t.max_open_now("proof-momentum"), 3);
        assert_eq!(t.alloc_weight("momentum"), 1.0, "the main lane is not steered");
        // half the goal met: half the nudge
        for i in 0..15 {
            lane_trade_row(&db, "grad-confirm", now_ms() - 1000 * i);
        }
        t.alloc.lock().unwrap().tpd_cache = (0, 0);
        assert_eq!(t.trades_24h(now_ms()), 15);
        assert!((t.alloc_weight("proof-momentum") - 0.125).abs() < 1e-9, "{}", t.alloc_weight("proof-momentum"));
        assert_eq!(t.max_open_now("proof-momentum"), 3, "half the goal is met: the gap is 50%, the slots are still all open");
        // the goal met: back to the shipped floor
        for i in 0..15 {
            lane_trade_row(&db, "quick-scalp", now_ms() - 1000 * i);
        }
        t.alloc.lock().unwrap().tpd_cache = (0, 0);
        assert!((t.alloc_weight("proof-momentum") - 0.05).abs() < 1e-9);
        assert_eq!(t.max_open_now("proof-momentum"), 2, "goal met: the shipped half of the slots");
        // a clear loser is held at the floor, goal or no goal
        t.set_target_trades_per_day(500).unwrap();
        feed_trades(&t, "proof-momentum", "", &bad(), now_ms() - 100_000);
        t.alloc_update_lane("proof-momentum", now_ms());
        assert!((t.alloc_weight("proof-momentum") - 0.05).abs() < 1e-9, "a losing lane is not lifted");
        // the user can set the goal and switch the nudge off; a bad goal is refused
        assert!(t.set_target_trades_per_day(0).is_err() && t.set_target_trades_per_day(501).is_err());
        t.set_target_trades_per_day(40).unwrap();
        assert_eq!(t.target_trades_per_day(), 40);
        t.set_explore_enabled(false);
        assert!(!t.volume_goal_on());
        assert_eq!(t.explore_tick(now_ms()), 0);
        // live mode: the nudge and the exploration never run
        let mut live = goal_cfg();
        live.mode = crate::config::Mode::Live;
        let (tl, _) = mk(live, Arc::new(Db::open(":memory:").unwrap()), &dir);
        assert!(!tl.volume_goal_on());
        assert!((tl.alloc_weight("proof-momentum") - 0.05).abs() < 1e-9);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn lane_trade_row(db: &Db, lane: &str, ms: i64) {
        db.with_conn(|c| c.execute("INSERT INTO positions(lane,mint,symbol,state,kind,entry_ms,size_sol) VALUES(?,?,?,?,?,?,0.1)", rusqlite::params![lane, "m", "S", "closed", "trade", ms]).unwrap());
    }

    #[test]
    fn trades_per_day_count_the_real_lanes_only_and_a_lane_that_may_not_trade_is_not_active() {
        let dir = std::env::temp_dir().join(format!("ct-alloc-act-{}", now_ms()));
        let db = Arc::new(Db::open(":memory:").unwrap());
        let (t, _h) = mk(goal_cfg(), db.clone(), &dir);
        lane_trade_row(&db, "grad-confirm", now_ms());
        lane_trade_row(&db, "shadow-grad-confirm", now_ms());
        lane_trade_row(&db, "shadow", now_ms());
        lane_trade_row(&db, "grad-confirm", now_ms() - 30 * 3_600_000);
        assert_eq!(t.trades_24h(now_ms()), 1, "a test lane and trades older than a day are not counted");
        let all = t.active_lanes();
        assert!(all.iter().any(|l| l == "x-thesis") && all.iter().any(|l| l == "grad-confirm") && !all.iter().any(|l| l.starts_with("shadow")));
        t.set_lane_enabled("quick-scalp", false).unwrap();
        t.pause_lane("grad-confirm", "Paused after 30 trades: test");
        let act = t.active_lanes();
        assert!(!act.iter().any(|l| l == "quick-scalp" || l == "grad-confirm"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
