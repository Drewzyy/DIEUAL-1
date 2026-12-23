//! Engine orchestrator (M2): Memecoin Monitor -> Scam Shield -> Token Picker, with events for the UI.
//! Paper only: nothing here signs or sends a transaction.

mod thesis_glue;
use crate::config::Config;
use crate::db::{Db, DecisionRow};
use crate::events::*;
use crate::hub::Hub;
use crate::monitor::{self, Incoming, MonitorState};
use crate::picker;
use crate::sprint;
use crate::pump::{solscan_token, FeedMsg, Trade};
use crate::rpc::{now_ms, Rpc, TradeFeed};
use crate::shield::rules::{ev, should_blacklist_creator, Outcome};
use crate::learning::{self, EntryFeatures, MISSED_MIN_SCORE, MISSED_WINDOW_MS};
use crate::trader::{Pick, Trader};
use crate::shield::{decide, ChainFacts, Decision, RugGate, RugOutcome, Shield, ShieldOpts, FALLBACK_SIZE_FACTOR, RUG_FALLBACK_NOTE};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, watch, Semaphore};

#[derive(Debug, Clone)]
pub struct EngineOpts {
    pub config: Config,
    pub db_path: String,
    pub rpc_url: String,
    pub feed_url: String,
    /// Sandbox only: metadata hosts blocked by the network policy count as a flagged pass instead of undecided.
    pub relax_egress: bool,
    pub sol_usd: Option<f64>,
    /// Where paper-trade JSONL and daily summaries go.
    pub logs_dir: String,
    /// Manual restart of a halted lane.
    pub clear_halt: bool,
    /// Run a scripted market instead of the live feeds (proves a full trade through the same engine).
    pub replay: Option<String>,
    /// Folder for the encrypted key file (only used if the OS vault fails). Default: next to the database.
    pub secrets_dir: Option<String>,
    /// True when CT_RPC_URL pinned the endpoint, so a saved key must not replace it.
    pub rpc_pinned: bool,
    /// Local address for the Chrome extension bridge, e.g. "127.0.0.1:8766". None = bridge off.
    pub bridge_addr: Option<String>,
}

impl EngineOpts {
    pub fn new(config: Config, db_path: &str) -> Self {
        // The Helius key (later) comes from env/secure storage, never from source. Public RPC is the default.
        let rpc_url = std::env::var("CT_RPC_URL").ok().filter(|s| !s.is_empty()).or_else(|| {
            std::env::var("HELIUS_API_KEY").ok().filter(|k| !k.is_empty()).map(|k| format!("https://mainnet.helius-rpc.com/?api-key={k}"))
        });
        EngineOpts {
            config,
            db_path: db_path.into(),
            rpc_url: rpc_url.unwrap_or_else(|| crate::rpc::PUBLIC_RPC.to_string()),
            feed_url: monitor::PUMPPORTAL_WS.into(),
            relax_egress: false,
            sol_usd: None,
            logs_dir: crate::datadir::DataLayout::beside_db(db_path).paper_logs().to_string_lossy().to_string(),
            clear_halt: false,
            replay: None,
            secrets_dir: None,
            rpc_pinned: std::env::var("CT_RPC_URL").ok().filter(|s| !s.is_empty()).is_some(),
            bridge_addr: None,
        }
    }

    /// The one data folder layout (see `datadir`): every path below comes from it.
    pub fn layout(&self) -> crate::datadir::DataLayout {
        crate::datadir::DataLayout::beside_db(&self.db_path)
    }

    /// The folder for secrets that fall back to an encrypted file.
    pub fn secrets_path(&self) -> std::path::PathBuf {
        match &self.secrets_dir {
            Some(d) => std::path::PathBuf::from(d),
            None => self.layout().secrets(),
        }
    }

    /// Where the raw feed recorder writes. None for an in-memory database.
    pub fn recordings_dir(&self) -> Option<std::path::PathBuf> {
        (self.db_path != ":memory:").then(|| self.layout().recordings())
    }

    /// Where the encrypted key file would live.
    pub fn key_store(&self) -> crate::secrets::KeyStore {
        crate::secrets::KeyStore::system(self.secrets_path())
    }

    /// Startup: if no environment override picked an endpoint, use the key saved in secure storage.
    /// The environment variable HELIUS_API_KEY and CT_RPC_URL still win (see `EngineOpts::new`).
    pub fn with_saved_key(mut self) -> Self {
        if !self.rpc_pinned && std::env::var("HELIUS_API_KEY").ok().filter(|k| !k.is_empty()).is_none() {
            if let Some(k) = self.key_store().load() {
                self.rpc_url = crate::secrets::helius_rpc_url(&k);
            }
        }
        self
    }
}

/// Paper fill realism presets (Settings). Harsher is safer for judging the strategy: it makes pretend trades
/// fail and slip more, like real ones often do. "Realistic" is the shipped default.
pub fn fill_preset(name: &str) -> Option<crate::paper::FillParams> {
    use crate::paper::FillParams;
    Some(match name {
        "optimistic" => FillParams { buy_fail_pct: 5.0, sell_fail_pct: 8.0, delay_ms_min: 200, delay_ms_max: 600, slippage_cap_pct: 25.0 },
        "realistic" => FillParams { buy_fail_pct: 10.0, sell_fail_pct: 15.0, delay_ms_min: 400, delay_ms_max: 1200, slippage_cap_pct: 15.0 },
        "harsh" => FillParams { buy_fail_pct: 20.0, sell_fail_pct: 25.0, delay_ms_min: 800, delay_ms_max: 2500, slippage_cap_pct: 10.0 },
        _ => return None,
    })
}

/// Settings the user changed in the app (stored in SQLite, never in config.json): today the paper fill realism.
/// Check and store the recorder settings (Settings > Recording). Returns the checked values.
pub fn save_recorder(db: &Db, json: &str) -> Result<crate::config::RecorderCfg, String> {
    let v: serde_json::Value = serde_json::from_str(json).map_err(|_| "Could not read those values.".to_string())?;
    let cur = db.kv_get("recorder.settings").and_then(|j| serde_json::from_str::<crate::config::RecorderCfg>(&j).ok()).unwrap_or_default();
    let c = crate::config::RecorderCfg {
        enabled: v["enabled"].as_bool().unwrap_or(cur.enabled),
        retention_days: v["retentionDays"].as_u64().map(|x| x as u32).unwrap_or(cur.retention_days),
        max_megabytes: v["maxMegabytes"].as_u64().map(|x| x as u32).unwrap_or(cur.max_megabytes),
    };
    if !(1..=365).contains(&c.retention_days) {
        return Err("Keep the recordings for 1 to 365 days.".into());
    }
    if !(50..=50_000).contains(&c.max_megabytes) {
        return Err("The size limit must be between 50 MB and 50,000 MB.".into());
    }
    db.kv_set("recorder.settings", &serde_json::to_string(&c).map_err(|e| e.to_string())?);
    Ok(c)
}

/// Raise the paper fee model to the live Global values (the higher value wins, SPEC 6 fee model) and take over the block 0
/// tax rate. Returns a plain sentence for the log.
pub fn apply_global_fees(cfg: &mut Config, g: &crate::rpc::GlobalFees) -> String {
    let mut notes = vec![];
    let live = g.pump_pct_per_side();
    if live > cfg.fees.model_pump_fun_pct_per_side + 1e-9 {
        notes.push(format!("pump.fun fee per side raised from {}% to {live}% (Global: protocol {} bps + creator {} bps)", cfg.fees.model_pump_fun_pct_per_side, g.fee_bps, g.creator_fee_bps));
        cfg.fees.model_pump_fun_pct_per_side = live;
        cfg.fees.pump_fun_creator_pct_per_side = (g.creator_fee_bps as f64 / 100.0).min(live);
    } else {
        notes.push(format!("pump.fun fee per side {live}% on chain (protocol {} bps + creator {} bps), model keeps {}%", g.fee_bps, g.creator_fee_bps, cfg.fees.model_pump_fun_pct_per_side));
    }
    cfg.fees.block0_tax_bps = g.block0_tax_bps;
    if g.block0_tax_bps > 0 {
        notes.push(format!("block 0 tax is ON: {} bps extra protocol fee in a coin's creation slot (paper fee model includes it)", g.block0_tax_bps));
    } else {
        notes.push("block 0 tax is 0".into());
    }
    if g.buyback_bps > 0 {
        notes.push(format!("buyback share {} bps (part of the protocol fee, not added)", g.buyback_bps));
    }
    notes.join("; ")
}

pub fn apply_user_overrides(cfg: &mut Config, db: &Db) {
    if let Some(r) = db.kv_get("recorder.settings").and_then(|j| serde_json::from_str::<crate::config::RecorderCfg>(&j).ok()) {
        cfg.recorder = r;
    }
    if let Some(v) = db.kv_get("boost.enabled") {
        cfg.post_grad_boost.enabled = v == "1";
    }
    if let Some(v) = db.kv_get(crate::trader::DAILY_LOSS_KEY) {
        cfg.risk.daily_loss_limit_enabled = v != "0";
    }
    if let Some(v) = db.kv_get(crate::trader::PAPER_UNLIMITED_KEY) {
        cfg.paper.max_learning = v != "0";
    }
    if let Some(p) = db.kv_get("paperfill").and_then(|j| serde_json::from_str::<serde_json::Value>(&j).ok()) {
        let f = |k: &str, d: f64| p[k].as_f64().unwrap_or(d);
        let cand = crate::paper::FillParams { buy_fail_pct: f("buyFailPct", cfg.paper_fill.buy_fail_pct), sell_fail_pct: f("sellFailPct", cfg.paper_fill.sell_fail_pct), delay_ms_min: f("delayMsMin", cfg.paper_fill.delay_ms_min as f64) as u32, delay_ms_max: f("delayMsMax", cfg.paper_fill.delay_ms_max as f64) as u32, slippage_cap_pct: f("slippageCapPct", cfg.paper_fill.slippage_cap_pct) };
        if cand.check().is_ok() {
            cfg.paper_fill.buy_fail_pct = cand.buy_fail_pct;
            cfg.paper_fill.sell_fail_pct = cand.sell_fail_pct;
            cfg.paper_fill.delay_ms_min = cand.delay_ms_min;
            cfg.paper_fill.delay_ms_max = cand.delay_ms_max;
            cfg.paper_fill.slippage_cap_pct = cand.slippage_cap_pct;
        }
    }
}

/// The config the app really runs on: shipped values, the user's paper fill choice, and applied learning changes.
pub fn effective_config(base: &Config, db: &Arc<Db>) -> Config {
    let mut c = base.clone();
    apply_user_overrides(&mut c, db);
    learning::Learner::new(db.clone(), None, &c).current_main().cfg
}

/// Validate and store a paper fill choice (a preset name or custom numbers), then return the values.
pub fn save_paper_fill(db: &Db, json: &str) -> Result<crate::paper::FillParams, String> {
    let v: serde_json::Value = serde_json::from_str(json).map_err(|_| "Could not read those values.".to_string())?;
    let p = if let Some(n) = v["preset"].as_str() {
        fill_preset(n).ok_or("Unknown preset.")?
    } else {
        let g = |k: &str| v[k].as_f64().ok_or_else(|| "Every number is needed.".to_string());
        crate::paper::FillParams { buy_fail_pct: g("buyFailPct")?, sell_fail_pct: g("sellFailPct")?, delay_ms_min: g("delayMsMin")? as u32, delay_ms_max: g("delayMsMax")? as u32, slippage_cap_pct: g("slippageCapPct")? }
    };
    p.check()?;
    let preset = v["preset"].as_str().unwrap_or("custom");
    db.kv_set("paperfill", &serde_json::json!({"preset": preset, "buyFailPct": p.buy_fail_pct, "sellFailPct": p.sell_fail_pct, "delayMsMin": p.delay_ms_min, "delayMsMax": p.delay_ms_max, "slippageCapPct": p.slippage_cap_pct}).to_string());
    Ok(p)
}

pub struct Ctx {
    cfg: Config,
    links: std::sync::Mutex<std::collections::HashMap<String, crate::shield::rules::SocialLinks>>,
    shield: Shield,
    /// Extra node reads for the holder balance and funding signals (only for coins that reach a lane decision).
    holder_checks: crate::holder_checks::HolderChecks,
    xmon: Arc<crate::xmon::XMon>,
    trader: Arc<Trader>,
    hub: Arc<Hub>,
    db: Arc<Db>,
    mon: Arc<MonitorState>,
    chain_slots: Semaphore,
    checking: AtomicU32,
    observing: AtomicU32,
    picked: AtomicU32,
    /// process_token tasks running now, and launches skipped because too many were already running.
    inflight_tokens: AtomicU32,
    dropped_tokens: AtomicU32,
    /// Coins taken out of the book (and their curve subscription released) because they never got going or the daily Helius budget is short.
    dropped_watch: AtomicU32,
    /// The coin lifecycle book of the strategy lanes (SPEC 4g): every launched coin, evaluated over its whole life.
    life: std::sync::Mutex<std::collections::HashMap<String, LifeCoin>>,
    /// Coins taken out of `life` while `life_tick` evaluates them: a verdict that arrives meanwhile is parked here and merged back.
    life_inflight: std::sync::Mutex<std::collections::HashMap<String, Option<ShieldVerdict>>>,
    /// Recent X community scores seen (one per coin), for the running bar of the attention lanes.
    x_scores: std::sync::Mutex<std::collections::VecDeque<f64>>,
    /// Live thesis signals from followed X accounts, by coin (SPEC 4e-2).
    thesis: thesis_glue::Book,
}

/// Scam Shield's verdict for a coin, computed once and cached. `Unchecked` (never reached the chain stage, for example a
/// backlog) is checked lazily the first time a lane wants the coin.
#[derive(Clone)]
enum ShieldVerdict {
    Unchecked,
    Pending,
    Passed(Box<ChainFacts>),
    Blocked(String),
    /// Scam Shield's chain stage ran and only SOFT rules blocked the coin: no lane may enter it, but the paper explorer may (learning mode).
    Soft(String, Box<ChainFacts>),
    /// Only a soft rule of the cheap stage blocked it, so the chain stage never ran: the explorer runs it when it is about to enter.
    SoftA(String),
}

/// One coin in the lifecycle book: its launch, the cached Scam Shield verdict and what each lane decided so far.
struct LifeCoin {
    t: FeedMsg,
    t0: i64,
    /// The book lets go of the coin at this time at the latest.
    until: i64,
    shield: ShieldVerdict,
    done: std::collections::HashSet<String>,
    closest: std::collections::HashMap<String, String>,
    /// Lifecycle version last evaluated (the coin is evaluated again only when a trade arrived, or at a special moment).
    seen_version: u64,
    /// This coin's X score has been added to the running record.
    x_recorded: bool,
    /// The coin's description has been given to the meta clustering.
    desc_set: bool,
    /// Launch metadata and proven creator boost points (SPEC 6g), measured once when the coin's links are known.
    boost: Option<LaunchMeta>,
    /// The paper explorer's one decision for this coin happens at this age (ms), drawn at random once; `explore_done` after it.
    explore_at: i64,
    explore_done: bool,
    /// Lanes whose entry was vetoed for a reason that changes with time: (earliest next try, tries so far). The lane is not done yet.
    veto_retry: std::collections::HashMap<String, (i64, u32)>,
    /// Chain checks run for this coin after launch (lazily) and when the next try may be made; tries the explorer made after the node could not be asked.
    chain_tries: u32,
    chain_next_ms: i64,
    explore_tries: u32,
}

/// What the launch itself and the creator's record say about a coin (SPEC 6g).
#[derive(Debug, Clone)]
struct LaunchMeta {
    facts: crate::launch_boost::LaunchFacts,
    boost: crate::launch_boost::Boost,
    dep: crate::deployers::Judgement,
}

impl LaunchMeta {
    /// Score points the coin gets: the launch metadata boost plus the proven creator boost.
    fn points(&self) -> f64 {
        self.boost.points + self.dep.boost_points
    }
}

fn launch_and_creator(ctx: &Ctx, t: &FeedMsg, links: &crate::shield::rules::SocialLinks, now: i64) -> LaunchMeta {
    let (lb, dp) = ctx.trader.boost_cfgs();
    launch_and_creator_with(ctx, t, links, now, &lb, &dp)
}

fn launch_and_creator_with(ctx: &Ctx, t: &FeedMsg, links: &crate::shield::rules::SocialLinks, now: i64, lb: &crate::config::LaunchBoostCfg, dp: &crate::config::DeployerCfg) -> LaunchMeta {
    let facts = crate::launch_boost::facts(links, t.market_cap_sol);
    let boost = crate::launch_boost::boost(&facts, lb);
    let dep = crate::deployers::judge(&ctx.db, dp, &t.trader_public_key, &t.mint, now, ctx.cfg.filters.funder.hub_creators as usize);
    LaunchMeta { facts, boost, dep }
}

/// The plain reason a creator rule stops this coin (reputation block or serial launcher), if one does.
fn creator_rule_block(m: &LaunchMeta) -> Option<String> {
    m.dep.block.clone().or_else(|| m.dep.serial_skip.clone())
}

/// What the followed account's post added to this entry (SPEC 4e-2), kept with the trade so the learning loop can measure it.
fn thesis_features(t: Option<&crate::xmon::thesis::ThesisCtx>, f: &mut EntryFeatures, now: i64) {
    if let Some(t) = t {
        f.thesis_boost = t.points;
        f.thesis_account = t.handle.clone();
        f.thesis_post = t.post_url.clone();
        f.thesis_age_secs = ((now - t.post_ms) as f64 / 1000.0).max(0.0);
    }
}

/// The cheap curve-stage, flow and buyer numbers of a coin for the learning-mode feature vector.
fn light_extras(ls: Option<&crate::rpc::LifeLight>, launch_price: f64, age_ms: i64) -> crate::curriculum::ExtraFeatures {
    ls.map(|ls| crate::curriculum::extras_from_life(ls, launch_price, age_ms)).unwrap_or_default()
}

fn launch_features(m: &LaunchMeta, f: &mut EntryFeatures) {
    f.launch_boost = m.boost.points;
    f.telegram = m.facts.telegram;
    f.socials = m.facts.socials;
    f.init_mcap_sol = m.facts.init_mcap_sol;
    f.deployer_tier = if m.dep.building { format!("{} (building)", m.dep.tier.name()) } else { m.dep.tier.name().to_string() };
    f.deployer_boost = m.dep.boost_points;
    f.creator_launches_1h = m.dep.serial_other;
}

impl Ctx {
    /// One link to show next to a coin (its website, else X, else Telegram), if its metadata has one.
    fn source_for(&self, mint: &str) -> Option<String> {
        self.links.lock().unwrap().get(mint).and_then(|l| l.best().map(String::from))
    }
}

fn status(hub: &Hub, agent: AgentId, color: StatusColor, line: impl Into<String>) {
    hub.emit(EngineEvent::Status(AgentStatus { agent, color, line: line.into() }));
}

async fn fetch_sol_usd() -> Option<f64> {
    let c = crate::net::http_client();
    let v: serde_json::Value = c
        .get("https://api.dexscreener.com/tokens/v1/solana/So11111111111111111111111111111111111111112")
        .timeout(Duration::from_secs(4))
        .send()
        .await
        .ok()?
        .json()
        .await
        .ok()?;
    v.as_array()?.iter().filter_map(|p| p["priceUsd"].as_str()?.parse::<f64>().ok()).next()
}

/// SOL in USD and its 24 h change in percent, from the same price feed as `fetch_sol_usd`.
async fn fetch_sol_price() -> Option<(f64, Option<f64>)> {
    let c = crate::net::http_client();
    let v: serde_json::Value = c
        .get("https://api.dexscreener.com/tokens/v1/solana/So11111111111111111111111111111111111111112")
        .timeout(Duration::from_secs(5))
        .send()
        .await
        .ok()?
        .json()
        .await
        .ok()?;
    let p = v.as_array()?.iter().find_map(|p| Some((p["priceUsd"].as_str()?.parse::<f64>().ok()?, p["priceChange"]["h24"].as_f64())))?;
    Some(p)
}

pub async fn run(opts: EngineOpts, hub: Arc<Hub>, stop: watch::Receiver<bool>) -> Result<(), String> {
    let db = Arc::new(Db::open(&opts.db_path)?);
    // outgoing connectors (Discord, generic webhook): queues and workers, nothing is sent until set up in Settings
    crate::notify::init(db.clone(), Arc::new(crate::notify::ConnSecrets::system(opts.secrets_path())), opts.config.mode == crate::config::Mode::Paper);
    let mut opts = opts;
    apply_user_overrides(&mut opts.config, &db);
    // the stock venue (paper only): it sleeps unless Stocks is switched on and Alpaca keys are saved
    crate::stocks::settings::Settings::seed_focus(&db, &opts.config.stocks.focus);
    let memory_file = (opts.db_path != ":memory:").then(|| opts.layout().pattern_memory().to_string_lossy().to_string());
    let stocks = crate::stocks::runtime::StocksEngine::with_memory(db.clone(), hub.clone(), Arc::new(crate::stocks::secrets::StockSecrets::system(opts.secrets_path())), Arc::new(crate::stocks::http::Real), memory_file.as_deref());
    if opts.replay.is_none() {
        tokio::spawn(stocks.clone().run(stop.clone()));
        stocks.start_background(stop.clone());
    }
    let rpc = Arc::new(Rpc::new(&opts.rpc_url, 6.0));
    hub.log(format!("engine: rpc endpoint {}", rpc.masked_url()));
    if opts.replay.is_none() {
        // the live fee fields of the pump program (including the block 0 tax): the paper fee model follows them
        match tokio::time::timeout(Duration::from_secs(6), rpc.global_fees()).await {
            Ok(Ok(g)) => hub.log(format!("engine: pump Global account read: {}", apply_global_fees(&mut opts.config, &g))),
            Ok(Err(e)) => hub.log(format!("engine: could not read the pump Global fee fields ({e}); using the fees in config.json")),
            Err(_) => hub.log("engine: reading the pump Global fee fields timed out; using the fees in config.json"),
        }
    }
    let sol_usd = match opts.sol_usd {
        Some(p) => p,
        None => fetch_sol_usd().await.unwrap_or(150.0),
    };
    hub.log(format!("engine: SOL price used for USD conversion: ${sol_usd:.2}"));
    // the followed-accounts commands need the engine context, which is built after the command handler
    let ctx_slot: Arc<std::sync::OnceLock<Arc<Ctx>>> = Arc::new(std::sync::OnceLock::new());
    let hub_log = hub.clone();
    let feed = if opts.replay.is_some() { TradeFeed::offline() } else { TradeFeed::spawn(rpc.ws_url(), Some(rpc.clone()), Arc::new(move |s| hub_log.log(s))) };
    let rec_dir = opts.recordings_dir().filter(|_| opts.replay.is_none());
    // the Strategy Lab replays these same recorded files (SPEC 6d); the last result is shown again after a restart
    let lab = crate::lab::Lab::new(db.clone(), hub.clone(), opts.config.clone(), rec_dir.clone());
    lab.emit();
    // the paper lane for the first minutes after a coin graduates to PumpSwap (SPEC 6g): off by default, detects BOOST first
    let boost_lane = crate::boost_lane::BoostLane::new(opts.config.post_grad_boost.clone(), opts.config.fees.clone(), db.clone(), Arc::new(crate::boost_lane::RpcChain(rpc.clone())), Arc::new(crate::boost_lane::DexPools));
    let trader = Trader::new(opts.config.clone(), db.clone(), hub.clone(), feed, if opts.replay.is_some() { None } else { Some(rpc.clone()) }, sol_usd, std::path::PathBuf::from(&opts.logs_dir), opts.replay.is_some());
    if opts.clear_halt {
        trader.clear_halts();
    }
    {
        // the Helius credit estimate of today survives a restart, and so does the budget the user chose
        let meter = &trader.feed.stats.meter;
        meter.set_budget(db.kv_get(crate::credits::BUDGET_KEY).and_then(|v| v.parse::<f64>().ok()).unwrap_or(opts.config.feed.helius_daily_budget));
        if let Some(v) = db.kv_get(crate::credits::USAGE_KEY) {
            meter.load_json(&v, now_ms());
        }
    }
    if opts.replay.is_none() {
        let all = feed_mode_saved(&db, &opts.config);
        trader.feed.set_all_trades(all);
        hub.log(format!("engine: trade feed mode: {}", if all { "every pump.fun trade (program-wide)" } else { "one subscription per watched coin" }));
    }
    // raw feed recording (SPEC 4f): every trade of a watched coin and every launch, compressed daily files for offline replay
    let recorder = rec_dir.map(|d| crate::recorder::Recorder::new(d, opts.config.recorder.clone()));
    if let Some(r) = &recorder {
        trader.feed.store.set_recorder(r.clone());
        r.spawn_flusher();
        hub.log(format!("engine: recording the raw feed to {} (keeps {} days, at most {} MB)", r.dir().display(), r.cfg().retention_days, r.cfg().max_megabytes));
    }
    {
        let tr = trader.clone();
        let rpc2 = rpc.clone();
        let hub2 = hub.clone();
        let store = opts.key_store();
        let db2 = db.clone();
        let pinned = opts.rpc_pinned;
        let replay = opts.replay.is_some();
        let rec2 = recorder.clone();
        let lab2 = lab.clone();
        let boost2 = boost_lane.clone();
        let slot = ctx_slot.clone();
        let stocks2 = stocks.clone();
        hub.set_command_handler(Arc::new(move |cmd| match cmd {
            // Markets: the stock venue (`stocks-market:on|off`, `stocks-money:`, `stocks-lane:`, `stocks-config:`, ...)
            c if c.starts_with("stocks-") => stocks2.command(c),
            // Markets: Crypto on or off (no new crypto entries when off; open positions are still managed)
            c if c.starts_with("crypto-market:") => match &c["crypto-market:".len()..] {
                v @ ("on" | "off") => {
                    db2.kv_set(crate::stocks::settings::CRYPTO_KEY, v);
                    tr.set_crypto_enabled(v == "on");
                    hub2.log(format!("engine: the Crypto market switch is {v}"));
                    stocks2.emit_view();
                    format!("Crypto is now {v}")
                }
                _ => "use on or off".to_string(),
            },
            // Settings > Strategy Lab: the post-grad-boost lane switch (`boost-set:on|off`)
            c if c.starts_with("boost-set:") => match &c["boost-set:".len()..] {
                "on" => {
                    boost2.set_enabled(true);
                    "post-grad-boost is on (paper). It still waits until the BOOST buy-and-burn has been seen.".to_string()
                }
                "off" => {
                    boost2.set_enabled(false);
                    "post-grad-boost is off".to_string()
                }
                _ => "use on or off".to_string(),
            },
            "kill" => {
                stocks2.kill_now();
                tr.kill("dashboard")
            }
            "resume" => {
                stocks2.resume_now();
                tr.resume_trading("dashboard")
            }
            "kill-state" => tr.kill_state().text,
            // before an update is installed: sell open positions the normal way (not the persistent kill switch)
            "update-close" => {
                stocks2.flatten_for_update();
                tr.close_for_update()
            }
            "update-close-cancel" => tr.cancel_update_close(),
            "open-count" => (tr.open_count() + stocks2.open_intraday()).to_string(),
            // Settings > Connections: "Watch all pump.fun trades" (`set-feed-mode:all` or `set-feed-mode:curve`) and its status
            c if c.starts_with("set-feed-mode:") => {
                let on = match &c["set-feed-mode:".len()..] {
                    "all" => true,
                    "curve" => false,
                    other => return format!("unknown feed mode {other:?} (use all or curve)"),
                };
                db2.kv_set(FEED_MODE_KEY, if on { "all" } else { "curve" });
                tr.feed.set_all_trades(on);
                hub2.log(format!("engine: trade feed mode: {}", if on { "every pump.fun trade (program-wide)" } else { "one subscription per watched coin" }));
                "saved".into()
            }
            "feed-mode" => feed_mode_json(&tr.feed, now_ms()),
            // Settings > Connections: "Helius use today" (an estimate counted on this computer) and the daily budget the engine keeps to
            "helius-usage" => {
                let mut v: serde_json::Value = serde_json::from_str(&helius_usage_json(&tr.feed, now_ms())).unwrap_or_default();
                let (reads, missed) = tr.quiet_read_counts();
                v["quietReads"] = reads.into();
                v["missedReads"] = missed.into();
                v.to_string()
            }
            c if c.starts_with("helius-budget:") => match c["helius-budget:".len()..].trim().parse::<f64>() {
                Ok(v) if (1_000.0..=10_000_000.0).contains(&v) => {
                    db2.kv_set(crate::credits::BUDGET_KEY, &format!("{v:.0}"));
                    tr.feed.stats.meter.set_budget(v);
                    hub2.log(format!("engine: the daily Helius budget is now {v:.0} credits"));
                    "saved".into()
                }
                _ => "the daily budget must be a number between 1,000 and 10,000,000 credits".into(),
            },
            // the Helius key was saved or removed: switch the RPC and the trade feed to the new endpoint, no restart
            "reload-rpc" => {
                if pinned || replay {
                    return "endpoint is pinned by CT_RPC_URL (or a replay), not changed".into();
                }
                let url = crate::secrets::rpc_url_for(store.effective_key().as_deref());
                rpc2.set_url(&url);
                tr.feed.set_ws_url(&rpc2.ws_url());
                hub2.log(format!("engine: rpc endpoint switched to {}", rpc2.masked_url()));
                format!("now using {}", rpc2.masked_url())
            }
            // daily loss limit switch: `set-daily-loss:on|off|off-confirmed`, `daily-loss` reads it
            "daily-loss" => serde_json::json!({"enabled": tr.lane("momentum").map(|l| l.risk.lock().unwrap().daily_loss_enabled()).unwrap_or(true), "mode": if tr.cfg.mode == crate::config::Mode::Live { "live" } else { "paper" }}).to_string(),
            // Strategy Lab: the "Same trade, different exits" table
            "twins-table" => serde_json::to_string(&tr.twins_table()).unwrap_or_default(),
            // paper "take every trade" switch: `set-paper-max-learning:on|off`, `paper-max-learning` reads it
            "paper-max-learning" => serde_json::json!({"enabled": tr.paper_unlimited(), "mode": if tr.cfg.mode == crate::config::Mode::Live { "live" } else { "paper" }}).to_string(),
            c if c.starts_with("set-paper-max-learning:") => match &c["set-paper-max-learning:".len()..] {
                "on" => tr.set_paper_unlimited(true, "Settings"),
                "off" => tr.set_paper_unlimited(false, "Settings"),
                _ => "use on or off".into(),
            },
            c if c.starts_with("set-daily-loss:") => match &c["set-daily-loss:".len()..] {
                "on" => tr.set_daily_loss_limit(true, false, "Settings"),
                "off" => tr.set_daily_loss_limit(false, false, "Settings"),
                "off-confirmed" => tr.set_daily_loss_limit(false, true, "Settings"),
                _ => "use on or off".into(),
            },
            c if c.starts_with("set-paper-fill:") => match save_paper_fill(&db2, &c["set-paper-fill:".len()..]) {
                Ok(p) => {
                    tr.exec.set_fill_params(p);
                    hub2.log(format!("engine: paper fill realism changed: buy fail {}%, sell fail {}%, delay {}-{} ms, sell slippage cap {}%", p.buy_fail_pct, p.sell_fail_pct, p.delay_ms_min, p.delay_ms_max, p.slippage_cap_pct));
                    "saved".into()
                }
                Err(e) => e,
            },
            c if c.starts_with("set-recorder:") => match save_recorder(&db2, &c["set-recorder:".len()..]) {
                Ok(r) => {
                    if let Some(rec) = &rec2 {
                        rec.set_cfg(r.clone());
                        rec.prune(now_ms());
                    }
                    hub2.log(format!("engine: recording settings changed: {}, keep {} days, at most {} MB", if r.enabled { "on" } else { "off" }, r.retention_days, r.max_megabytes));
                    "saved".into()
                }
                Err(e) => e,
            },
            "recorder-status" => match &rec2 {
                Some(r) => {
                    let (files, bytes, newest) = r.disk_use();
                    let c = r.cfg();
                    serde_json::json!({"enabled": c.enabled, "retentionDays": c.retention_days, "maxMegabytes": c.max_megabytes, "files": files, "bytes": bytes, "newest": newest, "dir": r.dir().display().to_string()}).to_string()
                }
                None => serde_json::json!({"enabled": false, "files": 0, "bytes": 0, "off": true}).to_string(),
            },
            // Settings > Advanced: the Resource use line
            // Dashboard, "Why no trades?": the last hour stage by stage (`diagnostics`, JSON) and the same as text to copy (`diagnostics-report`)
            c @ ("diagnostics" | "diagnostics-report") => {
                let now = now_ms();
                let inputs = diagnostics_inputs(&tr, slot.get().map(|c| c.as_ref()), &db2, &rpc2.url(), now);
                let d = crate::diagnostics::build(&db2, now, &inputs);
                if c == "diagnostics" { serde_json::to_string(&d).unwrap_or_default() } else { crate::diagnostics::report_text(&d, &inputs) }
            }
            "resource-use" => {
                let (ev, sent) = hub2.rates();
                let mut r = crate::resource::ResourceUse { ram_mb: crate::resource::rss_bytes().map(|b| b as f64 / 1_048_576.0).unwrap_or(0.0), db_mb: db2.size_bytes() as f64 / 1_048_576.0, events_per_sec: ev, sent_per_sec: sent, coins_tracked: tr.feed.store.active(), trades_stored: tr.feed.store.total_trades(), life_coins: slot.get().map(|c| c.life.lock().unwrap().len()).unwrap_or(0), helius_credits: tr.feed.stats.meter.today(now_ms()).total, helius_budget: tr.feed.stats.meter.budget(), line: String::new() };
                r.line = crate::resource::line(&r);
                serde_json::to_string(&r).unwrap_or_default()
            }
            c if c.starts_with("undo-change:") || c.starts_with("approve-change:") || c.starts_with("explore-revert") || c.starts_with("lm-") => {
                let out = tr.learning_command(c);
                hub2.emit(EngineEvent::Flow(Box::new(crate::flow::build(&tr, now_ms()))));
                out
            }
            // Settings, Learning: the soft daily goal for paper trades (`target-set:<n>`) and the exploration budget switch (`explore-set:on|off`)
            c if c.starts_with("target-set:") || c.starts_with("explore-set:") => {
                let out = if let Some(n) = c.strip_prefix("target-set:") {
                    match n.trim().parse::<u32>().map_err(|_| "The target is a whole number of trades a day.".to_string()).and_then(|n| tr.set_target_trades_per_day(n).map(|_| format!("Target: {n} paper trades a day (a soft goal, not a limit)."))) {
                        Ok(t) | Err(t) => t,
                    }
                } else {
                    let on = &c["explore-set:".len()..] == "on";
                    tr.set_explore_enabled(on);
                    format!("The exploration budget is {}.", if on { "on" } else { "off" })
                };
                hub2.emit(EngineEvent::Flow(Box::new(crate::flow::build(&tr, now_ms()))));
                out
            }
            // Strategy Lab (SPEC 6d): `lab-run` or `lab-run:{"days":7}`, `lab-cancel`
            c if c == "lab-run" || c.starts_with("lab-run:") => {
                let p: crate::lab::LabParams = c.strip_prefix("lab-run:").and_then(|j| serde_json::from_str(j).ok()).unwrap_or_default();
                lab2.start(p, now_ms())
            }
            "lab-cancel" => lab2.cancel(),
            // the app tells the feed about something it did by itself (e.g. "Updated to v0.2.0 by itself")
            c if c.starts_with("activity-note:") => {
                let text: String = c["activity-note:".len()..].chars().take(200).collect();
                hub2.emit(EngineEvent::Activity { ts: now_ms(), agent: AgentId::Executor, text: text.clone(), mint: None, source_url: None });
                text
            }
            c if c.starts_with("lab-sweep:") => {
                #[derive(serde::Deserialize, Default)]
                #[serde(default)]
                struct P {
                    lane: String,
                    days: u32,
                }
                let p: P = serde_json::from_str(&c["lab-sweep:".len()..]).unwrap_or_default();
                lab2.start_sweep(p.lane, p.days, now_ms())
            }
            c if c.starts_with("lab-compare:") => {
                #[derive(serde::Deserialize, Default)]
                #[serde(default)]
                struct P {
                    lane: String,
                    days: u32,
                }
                let p: P = serde_json::from_str(&c["lab-compare:".len()..]).unwrap_or_default();
                lab2.start_compare(p.lane, p.days, now_ms())
            }
            // lane switches: `lane-set:<lane>:on|off`, `lane-resume:<lane>` (clears an auto-pause)
            c if c.starts_with("lane-set:") => {
                let mut it = c["lane-set:".len()..].splitn(2, ':');
                let (lane, on) = (it.next().unwrap_or(""), it.next().unwrap_or(""));
                match (on, tr.set_lane_enabled(lane, on == "on")) {
                    ("on" | "off", Ok(())) => {
                        hub2.emit(EngineEvent::Lanes(Box::new(crate::lab::lanes_view(&tr, now_ms()))));
                        format!("{lane} is now {on}")
                    }
                    ("on" | "off", Err(e)) => e,
                    _ => "use on or off".into(),
                }
            }
            // Settings > Strategy Lab > Trader presets and lane options: `lane-opt:<lane>:structure|recheck:on|off`, `lane-opt:<lane>:preset:none|setuh|tjr`
            c if c.starts_with("lane-opt:") => {
                let mut it = c["lane-opt:".len()..].splitn(3, ':');
                let (lane, key, val) = (it.next().unwrap_or(""), it.next().unwrap_or(""), it.next().unwrap_or(""));
                match tr.set_lane_opt(lane, key, val) {
                    Ok(()) => {
                        hub2.emit(EngineEvent::Lanes(Box::new(crate::lab::lanes_view(&tr, now_ms()))));
                        format!("{lane}: {key} is now {val}")
                    }
                    Err(e) => e,
                }
            }
            // Settings > Strategy Lab > Allocator: `alloc-set:enabled:on|off`, `alloc-set:floor:<percent>`, `alloc-set:min:<trades>`
            c if c.starts_with("alloc-set:") => {
                let mut it = c["alloc-set:".len()..].splitn(2, ':');
                let (key, val) = (it.next().unwrap_or(""), it.next().unwrap_or(""));
                match tr.alloc_set(key, val) {
                    Ok(()) => {
                        hub2.emit(EngineEvent::Lanes(Box::new(crate::lab::lanes_view(&tr, now_ms()))));
                        format!("Allocator: {key} is now {val}")
                    }
                    Err(e) => e,
                }
            }
            // Settings > X Monitor > Followed accounts: `xf-add:<handle>`, `xf-remove:`, `xf-mute:`, `xf-unmute:`, `xf-accept:`, `xf-dismiss:`
            c if c.starts_with("xf-") => match slot.get() {
                Some(ctx) => thesis_glue::follow_command(ctx, c, now_ms()),
                None => "The engine is still starting. Try again in a moment.".into(),
            },
            c if c.starts_with("lane-resume:") => {
                let lane = &c["lane-resume:".len()..];
                let was = tr.resume_lane(lane);
                hub2.emit(EngineEvent::Lanes(Box::new(crate::lab::lanes_view(&tr, now_ms()))));
                if was { format!("{lane} resumed") } else { format!("{lane} was not paused") }
            }
            _ => format!("unknown command {cmd}"),
        }));
    }
    trader.restore_learning();
    {
        let mut checks = trader.exec.skipped_checks();
        if opts.relax_egress {
            checks.push(crate::exec::SkippedCheck { name: "Coin links and image check".into(), why: "This computer's network blocks the sites that hold coin links, so those checks are flagged instead of blocking. This is a test setting and is off in the real app.".into() });
        }
        hub.emit(EngineEvent::Skipped { executor: trader.exec.name().into(), checks });
    }
    let resumed = trader.resume();
    if trader.is_killed() {
        hub.log("engine: KILL SWITCH is on (saved in SQLite): no new buys. Open positions are being sold. Resume trading needs an explicit resume.");
    }
    if resumed > 0 {
        hub.log(format!("engine: resumed {resumed} open paper position(s) from SQLite"));
    }
    trader.spawn_ticker(stop.clone());
    // Chrome extension bridge: it gets its own Shield for "Check this coin" and no handle to the trader at all.
    // ONE RugCheck client for the whole app (2 in flight, rate limited, cached per mint).
    let rug_client = Arc::new(crate::shield::net::RugCheck::new());
    // X Monitor + Thesis Finder: the extension reads x.com and sends results over the bridge (SPEC 4e). No handle to the trader.
    let xmon = crate::xmon::XMon::new(db.clone(), hub.clone(), opts.config.x_monitor.clone());
    if let Some(addr) = &opts.bridge_addr {
        let checker = Arc::new(crate::bridge::ShieldChecker { shield: Arc::new(Shield::with_rugcheck(opts.config.clone(), db.clone(), rpc.clone(), ShieldOpts { relax_egress: opts.relax_egress }, rug_client.clone())), hub: hub.clone(), db: db.clone() });
        let bridge = crate::bridge::Bridge::new(hub.clone(), db.clone(), checker);
        bridge.set_xmon(xmon.clone());
        match bridge.serve(addr).await {
            Ok(a) => hub.log(format!("engine: Chrome extension bridge on ws://{a} (pinned extension only, pairing required)")),
            Err(e) => hub.log(format!("engine: Chrome extension bridge NOT started: {e}")),
        }
    }
    let holder_checks = crate::holder_checks::HolderChecks::new(rpc.clone(), db.clone());
    let shield = Shield::with_rugcheck(opts.config.clone(), db.clone(), rpc, ShieldOpts { relax_egress: opts.relax_egress }, rug_client.clone());
    let mon = Arc::new(MonitorState::default());
    let ctx = Arc::new(Ctx {
        links: Default::default(),
        cfg: opts.config.clone(),
        shield,
        holder_checks,
        xmon: xmon.clone(),
        trader: trader.clone(),
        hub: hub.clone(),
        db: db.clone(),
        mon: mon.clone(),
        chain_slots: Semaphore::new(6),
        checking: AtomicU32::new(0),
        observing: AtomicU32::new(0),
        picked: AtomicU32::new(0),
        inflight_tokens: AtomicU32::new(0),
        dropped_tokens: AtomicU32::new(0),
        dropped_watch: AtomicU32::new(0),
        life: Default::default(),
        life_inflight: Default::default(),
        x_scores: Default::default(),
        thesis: Default::default(),
    });
    let _ = ctx_slot.set(ctx.clone());

    tokio::spawn(life_loop(ctx.clone(), stop.clone()));
    tokio::spawn(market_loop(ctx.clone(), boost_lane.clone(), stop.clone()));
    tokio::spawn(boost_loop(ctx.clone(), boost_lane.clone(), stop.clone()));
    status(&hub, AgentId::TopGainers, StatusColor::Grey, "Not active yet (later version)");
    xmon.tick(now_ms());
    status(&hub, AgentId::TopTraderMonitor, StatusColor::Grey, "Off in version 1");

    let (tx, mut rx) = mpsc::unbounded_channel();
    let _keep_tx;
    if let Some(name) = &opts.replay {
        let sc = crate::replay::scenario(name).ok_or_else(|| format!("unknown replay scenario {name:?} (use hot or dump)"))?;
        mon.connected.store(true, Ordering::Relaxed);
        mon.last_msg_ms.store(now_ms(), Ordering::Relaxed);
        hub.log(format!("REPLAY: scripted market {:?}. Every number below is replayed, not live.", sc.name));
        tokio::spawn(replay_drive(ctx.clone(), sc));
        _keep_tx = Some(tx);
    } else {
        _keep_tx = None;
        tokio::spawn(monitor::run(opts.feed_url.clone(), tx, mon.clone(), hub.clone(), stop.clone()));
    }

    let mut tick = tokio::time::interval(Duration::from_secs(2));
    let mut last_usage_save = 0i64;
    let mut health = crate::health::HealthTracker::default();
    let mut last_warn = String::new();
    let mut stop = stop;
    let day_start = |n: i64| crate::timefmt::local_day_start(n);
    // the day's Scam Shield summary and the funnel are dozens of scans over the decisions table: refreshed every 15 s, not every 2 s
    let mut last_slow_view = 0i64;
    let mut slow_cache: Option<(u32, u32, u32)> = None;
    loop {
        tokio::select! {
            _ = stop.changed() => { if *stop.borrow() { break; } }
            m = rx.recv() => match m {
                Some(Incoming::Create(t)) => {
                    crate::deployers::record_create(&db, &t.mint, &t.trader_public_key, now_ms());
                    if let Some(guard) = InflightGuard::try_take(&ctx) {
                        let c = ctx.clone();
                        tokio::spawn(async move {
                            process_token(c, t).await;
                            drop(guard);
                        });
                    } else {
                        let n = ctx.dropped_tokens.fetch_add(1, Ordering::Relaxed) + 1;
                        if n == 1 || n % 500 == 0 {
                            hub.log(format!("engine: {MAX_INFLIGHT_TOKENS} coins already being checked, skipped a new launch ({n} skipped so far)"));
                        }
                    }
                }
                Some(Incoming::Migrate(t)) => {
                    crate::deployers::record_migration(&db, &t.mint, now_ms());
                    boost_lane.on_migration(&t.mint, &db.token_symbol(&t.mint), now_ms());
                    trader.on_migration(&t.mint);
                    hub.emit(EngineEvent::Activity { ts: now_ms(), agent: AgentId::MemecoinMonitor, text: format!("Migration to the DEX seen: {}", short_mint(&t.mint)), mint: Some(t.mint.clone()), source_url: None });
                }
                None => break,
            },
            _ = tick.tick() => {
                let now = now_ms();
                if now - last_usage_save >= 30_000 {
                    last_usage_save = now;
                    ctx.db.kv_set(crate::credits::USAGE_KEY, &ctx.trader.feed.stats.meter.save_json(now));
                }
                crate::notify::maybe_daily_summary(&ctx.db, now);
                // Memecoin Monitor: the new-coin feed AND the buy/sell data (a coin scores 0 without it)
                let created = mon.created.load(Ordering::Relaxed);
                let fh = feed_health(&ctx, &mut health, &rug_client, now);
                hub.emit(EngineEvent::FeedHealth(fh.clone()));
                if mon.connected.load(Ordering::Relaxed) {
                    let ago = (now - mon.last_msg_ms.load(Ordering::Relaxed)) / 1000;
                    if fh.warn != last_warn {
                        if !fh.warn.is_empty() {
                            crate::vault::situation(&ctx.db, now, "feed-warning", "Feed health warning", &fh.warn, "");
                            crate::notify::emit(crate::notify::Event::Health { ts: now, kind: "feed".into(), text: fh.warn.clone() });
                        }
                        last_warn = fh.warn.clone();
                    }
                    if !fh.warn.is_empty() {
                        status(&hub, AgentId::MemecoinMonitor, StatusColor::Red, "No buy/sell data arriving: every coin scores 0");
                    } else if fh.all_trades && fh.coins_tracked > 0 {
                        status(&hub, AgentId::MemecoinMonitor, StatusColor::Green, format!("Live, every pump.fun trade: {} trades/min on {} coins, {created} new coins seen", fh.trades_last_min, fh.coins_tracked));
                    } else if fh.watched == 0 {
                        status(&hub, AgentId::MemecoinMonitor, StatusColor::Green, format!("Live: {created} new coins seen, last message {ago} s ago"));
                    } else {
                        status(&hub, AgentId::MemecoinMonitor, StatusColor::Green, format!("Live. {} trades/min on {} coins", fh.trades_last_min, fh.watched.max(fh.coins_tracked)));
                    }
                } else if mon.no_buys() {
                    status(&hub, AgentId::MemecoinMonitor, StatusColor::Red, "Feed down for over 5 s: NO BUYS until it reconnects");
                } else {
                    status(&hub, AgentId::MemecoinMonitor, StatusColor::Amber, "Connecting to the live feed");
                }
                if now - last_slow_view >= SLOW_VIEW_MS || slow_cache.is_none() {
                    last_slow_view = now;
                    let (checked, blocked, passed, by) = db.summary(day_start(now));
                    hub.emit(EngineEvent::ShieldSummary { ts: now, checked, blocked, passed, by_reason: by });
                    hub.emit(EngineEvent::Funnel(funnel_view(&ctx, day_start(now), now)));
                    slow_cache = Some((checked, blocked, passed));
                }
                let (_, blocked, passed) = slow_cache.unwrap_or((0, 0, 0));
                ctx.xmon.tick(now);
                let chk = ctx.checking.load(Ordering::Relaxed);
                status(&hub, AgentId::ScamShield, if chk > 0 { StatusColor::Green } else { StatusColor::Amber }, format!("Checking {chk} coins. Today: {blocked} blocked, {passed} passed"));
                let obs = ctx.observing.load(Ordering::Relaxed);
                status(&hub, AgentId::TokenPicker, if obs > 0 { StatusColor::Green } else { StatusColor::Amber }, format!("Watching {obs} coins for 60 s each, {} coins followed by the strategy lanes. {} picked so far", life_count(&ctx), ctx.picked.load(Ordering::Relaxed)));
            }
        }
    }
    Ok(())
}

/// Numbers for the health line. `watched` counts coins we are collecting trades for.
const FEED_MODE_KEY: &str = "feed_mode";

/// The saved "Watch all pump.fun trades" choice, else the config default.
fn feed_mode_saved(db: &Db, cfg: &Config) -> bool {
    match db.kv_get(FEED_MODE_KEY).as_deref() {
        Some("all") => true,
        Some("curve") => false,
        _ => cfg.feed.all_trades,
    }
}

/// The live state the "Why no trades?" report needs, next to what the database holds.
fn diagnostics_inputs(tr: &Trader, ctx: Option<&Ctx>, db: &Db, node_url: &str, now: i64) -> crate::diagnostics::Inputs {
    use std::sync::atomic::Ordering::Relaxed;
    let feed = &tr.feed;
    let st = &feed.stats;
    let last = st.last_trade_ms.load(Relaxed);
    let ago = |ms: i64| (ms > 0).then(|| (now - ms).max(0) / 1000);
    let o = tr.rpc_outcomes();
    let n = |f: fn(&crate::rpc::CallOutcomes) -> &std::sync::atomic::AtomicU64| o.as_deref().map(|x| f(x).load(Relaxed)).unwrap_or(0);
    let trades_up = feed.connected.load(Relaxed);
    crate::diagnostics::Inputs {
        version: db.kv_get("app.last_version").unwrap_or_default(),
        crypto_on: tr.crypto_enabled(),
        paper: tr.cfg.mode == crate::config::Mode::Paper,
        killed: tr.is_killed(),
        updating: tr.is_updating(),
        coins_feed: ctx.map(|c| c.mon.connected.load(Relaxed)).unwrap_or(false),
        trades_feed: trades_up,
        last_trade_ago_s: ago(last),
        trades_last_hour: st.trades_last_minutes(now, 60) as u64,
        watched: feed.store.held() as u32,
        feed_warning: if trades_up { String::new() } else { crate::net::mask(&st.last_error()) },
        node: node_url.to_string(),
        helius_key: node_url.contains("helius") && node_url.contains("api-key="),
        node_ok: n(|x| &x.ok),
        node_shed: n(|x| &x.shed),
        node_limited: n(|x| &x.limited),
        node_failed: n(|x| &x.failed),
        node_limited_ago_s: o.as_deref().and_then(|x| ago(x.last_limited_ms.load(Relaxed))),
        node_shed_ago_s: o.as_deref().and_then(|x| ago(x.last_shed_ms.load(Relaxed))),
        credits: st.meter.today(now).total,
        budget: st.meter.budget(),
        level: st.meter.refresh(now) as u8,
        open_positions: tr.open_count(),
        learning_on: tr.lane_enabled(&tr.cfg.learning_mode.explorer.style),
        paper_unlimited: tr.cfg.paper.max_learning,
    }
}

/// Helius use today for Settings > Connections: what was used (an estimate), what it was spent on, the budget and what the engine is doing about it.
pub fn helius_usage_json(feed: &crate::rpc::TradeFeed, now: i64) -> String {
    let m = &feed.stats.meter;
    let t = m.today(now);
    let level = m.refresh(now);
    let (slot, other, coins) = feed.stats.bytes_today(now, 5);
    let mb = |b: u64| (b as f64 / 1e4).round() / 100.0;
    serde_json::json!({
        "slotMb": mb(slot),
        "otherMb": mb(other),
        "coins": coins.iter().map(|(m, b)| serde_json::json!({"mint": m, "mb": mb(*b), "credits": (*b as f64 / 1e6 * crate::credits::CREDITS_PER_MB).round()})).collect::<Vec<_>>(),
        "estimate": true,
        "totalCredits": t.total.round(),
        "rpcCredits": t.rpc_credits.round(),
        "rpcCalls": t.calls,
        "streamMb": (t.ws_mb * 10.0).round() / 10.0,
        "streamCredits": t.ws_credits.round(),
        "connections": t.connects,
        "budget": m.budget(),
        "level": level as u8,
        "levelText": match level { crate::credits::Level::Normal => "Normal: on track for the budget.", crate::credits::Level::Saving => "Saving: slower reads, fewer lookups, quiet coins dropped sooner.", crate::credits::Level::Minimum => "Minimum: the budget is used up. Only open positions are read and the stream is cut to the busiest coins." },
        "freePerDay": crate::credits::FREE_PER_DAY.round(),
        "top": t.by_method.iter().take(6).map(|(k, n, c)| serde_json::json!({"method": k, "calls": n, "credits": c.round()})).collect::<Vec<_>>(),
    })
    .to_string()
}

/// The feed mode and what the data costs, for Settings > Connections.
pub fn feed_mode_json(feed: &crate::rpc::TradeFeed, now: i64) -> String {
    let (mb, credits) = feed.stats.data_rate(now);
    serde_json::json!({
        "allTrades": feed.all_trades(),
        "coinsTracked": feed.store.active(),
        "mbPerDay": (mb * 10.0).round() / 10.0,
        "creditsPerDay": credits.round(),
        "freeCreditsPerMonth": crate::rpc::HELIUS_FREE_CREDITS_PER_MONTH,
        "programSubscribed": feed.stats.program_sub.load(std::sync::atomic::Ordering::Relaxed),
    })
    .to_string()
}

fn feed_health(ctx: &Ctx, tracker: &mut crate::health::HealthTracker, rug: &crate::shield::net::RugCheck, now: i64) -> FeedHealthView {
    use std::sync::atomic::Ordering::Relaxed;
    let feed = &ctx.trader.feed;
    let st = &feed.stats;
    let watched = feed.store.held() as u32;
    let (mb_per_day, credits_per_day) = st.data_rate(now);
    let trades_connected = feed.connected.load(Relaxed);
    let last = st.last_trade_ms.load(Relaxed);
    let warn = tracker.warn(now, watched, trades_connected, last);
    FeedHealthView {
        ts: now,
        coins_connected: ctx.mon.connected.load(Relaxed),
        trades_connected,
        watched,
        subs_active: st.subs_active.load(Relaxed) as u32,
        trades_last_min: st.trades_within(now, 60_000),
        trades_total: st.trades_total.load(Relaxed),
        last_trade_ms: last,
        last_error: st.last_error(),
        warn,
        rug_requests: rug.requests.load(Relaxed),
        rug_failures: rug.failures.load(Relaxed),
        all_trades: feed.all_trades(),
        coins_tracked: feed.store.active() as u32,
        lifecycle_coins: life_count(ctx) as u32,
        mb_per_day,
        credits_per_day,
    }
}

fn funnel_view(ctx: &Ctx, since: i64, now: i64) -> FunnelView {
    let f = ctx.db.funnel(since, 10);
    FunnelView {
        ts: now,
        in_progress: f.seen.saturating_sub(f.blocked + f.scored),
        seen: f.seen,
        blocked: f.blocked,
        blocked_reasons: f.blocked_reasons,
        scored: f.scored,
        scored_no_trades: f.scored_no_trades,
        best_score: f.best_score,
        best_symbol: f.best_symbol,
        min_score: ctx.cfg.observation.min_score,
        best_blocked_by: f.best_blocked_by,
        picked: f.picked,
        bought: f.bought,
        rug_fallback_passed: f.rug_fallback_passed,
        rug_fallback_blocked: f.rug_fallback_blocked,
        feed_coins: ctx.trader.feed.store.active() as u32,
        lanes_following: life_count(ctx) as u32,
        all_trades: ctx.trader.feed.all_trades(),
    }
}

fn short_mint(m: &str) -> String {
    crate::shield::rules::short(m)
}

fn flags(d: &Decision) -> String {
    let f: Vec<String> = d.results.iter().filter(|r| r.outcome == Outcome::NotAvailable || r.outcome == Outcome::Undecided || r.code == "RUGCHECK_WARN").map(|r| format!("{}: {}", r.name, r.detail)).collect();
    if f.is_empty() { String::new() } else { format!(" Flags: {}", f.join(" | ")) }
}

/// Persist the stage decision and tell the UI.
fn record(ctx: &Ctx, t: &FeedMsg, stage: &str, d: &Decision) {
    let now = now_ms();
    let (outcome, reason, detail, mut evidence) = match &d.block {
        Some(b) => ("block", b.code.clone(), b.detail.clone(), b.evidence.clone()),
        None if stage == "rugcheck-fallback" => ("pass", String::new(), format!("{RUG_FALLBACK_NOTE}. {} on-chain checks all passed; half trade size if bought.", d.results.len().saturating_sub(1)), vec![]),
        None => ("pass", String::new(), format!("{} checks done, none blocked.{}", d.results.len(), flags(d)), vec![]),
    };
    if evidence.is_empty() {
        evidence = d.results.iter().flat_map(|r| r.evidence.clone()).take(3).collect();
    }
    if evidence.is_empty() {
        evidence.push(ev("Token on Solscan", solscan_token(&t.mint)));
    }
    if stage == "rugcheck-fallback" {
        // RugCheck was down for this coin: one note per hour is enough
        let hour = (now / 3_600_000).to_string();
        if ctx.db.kv_get("vault.rug_hour").as_deref() != Some(hour.as_str()) {
            ctx.db.kv_set("vault.rug_hour", &hour);
            crate::notify::emit(crate::notify::Event::Health { ts: now, kind: "rugcheck".into(), text: format!("RugCheck could not rate {}; the bot used its own on-chain checks.", t.symbol) });
            crate::vault::situation(&ctx.db, now, "rugcheck-outage", "RugCheck outage", &format!("RugCheck could not rate {} (the on-chain fallback decided: {outcome}). {detail}", t.symbol), &t.mint);
        }
    }
    ctx.db.insert_decision(&DecisionRow { ts: now, mint: t.mint.clone(), symbol: t.symbol.clone(), stage: stage.into(), outcome: outcome.into(), reason: reason.clone(), detail: detail.clone(), verdict: d.verdict.into() });
    ctx.hub.emit(EngineEvent::Verdict { ts: now, mint: t.mint.clone(), symbol: t.symbol.clone(), stage: stage.into(), outcome: outcome.into(), reason: reason.clone(), detail: detail.clone(), verdict: d.verdict.into(), evidence });
    let text = if outcome == "block" { format!("Blocked {} at {stage}: {reason}. {detail}", t.symbol) } else { format!("{} passed {stage} ({})", t.symbol, d.verdict) };
    ctx.hub.emit(EngineEvent::Decision { ts: now, agent: AgentId::ScamShield, text: text.clone() });
    if outcome == "block" {
        ctx.hub.emit(EngineEvent::Activity { ts: now, agent: AgentId::ScamShield, text, mint: Some(t.mint.clone()), source_url: ctx.source_for(&t.mint) });
    }
}

fn pulse(ctx: &Ctx, from: AgentId, to: AgentId, text: String, mint: &str) {
    ctx.hub.emit(EngineEvent::Pulse { from, to, text: text.clone() });
    ctx.hub.emit(EngineEvent::Activity { ts: now_ms(), agent: from, text, mint: Some(mint.into()), source_url: ctx.source_for(mint) });
}

/// Most coins checked at the same moment. A launch flood while the database or the node is slow would otherwise pile up
/// tasks without limit; a coin skipped here is simply never seen (a normal pump.fun hour holds a few hundred at most).
const MAX_INFLIGHT_TOKENS: u32 = 400;

/// The chain checks could not be run (the node was busy, rate limiting or unreachable) and nothing in them says the coin is unsafe: the coin is
/// UNDECIDED, not blocked. A check that was really answered (a mint authority is set, a bundle, a dev snipe) always wins over this.
pub fn chain_needs_retry(results: &[crate::shield::rules::CheckResult]) -> bool {
    use crate::shield::rules::Outcome;
    let transient = results.iter().any(|r| r.blocks() && r.outcome == Outcome::Undecided && crate::rpc::is_transient_node_error(&r.detail));
    let answered_hard_block = results.iter().any(|r| r.blocks() && r.outcome == Outcome::Block && crate::curriculum::is_hard_code(&r.code));
    transient && !answered_hard_block
}

/// How long to wait before the chain checks of a coin are tried again after the node could not be asked, and how many tries a coin gets.
pub fn chain_retry_gap_ms() -> i64 {
    if cfg!(test) { 300 } else { 4_000 }
}
pub const CHAIN_TRIES: u32 = 3;

/// The fewest trades a coin must show before its chain checks (about 6 node calls) are made at launch. Most launches never get a third
/// trade; they are not looked up at all, and a lane that wants one later asks Scam Shield then (the `Unchecked` path).
pub fn chain_check_min_trades(level: crate::credits::Level) -> u32 {
    match level {
        crate::credits::Level::Normal => 5,
        crate::credits::Level::Saving => 8,
        crate::credits::Level::Minimum => u32::MAX,
    }
}

/// Counts one running process_token; released on drop even if the task panics.
struct InflightGuard(Arc<Ctx>);

impl InflightGuard {
    fn try_take(ctx: &Arc<Ctx>) -> Option<InflightGuard> {
        if ctx.inflight_tokens.fetch_add(1, Ordering::AcqRel) >= MAX_INFLIGHT_TOKENS {
            ctx.inflight_tokens.fetch_sub(1, Ordering::AcqRel);
            return None;
        }
        Some(InflightGuard(ctx.clone()))
    }
}

impl Drop for InflightGuard {
    fn drop(&mut self) {
        self.0.inflight_tokens.fetch_sub(1, Ordering::AcqRel);
    }
}

async fn process_token(ctx: Arc<Ctx>, t: FeedMsg) {
    process_token_at(ctx, t, now_ms()).await
}

/// `process_token` for a coin launched at `t0` (the live path passes now; the integration test passes a past time instead of waiting out the watch).
async fn process_token_at(ctx: Arc<Ctx>, t: FeedMsg, t0: i64) {
    ctx.db.upsert_token(&t.mint, t0, &t.name, &t.symbol, &t.trader_public_key, t.market_cap_sol);
    if let Some(r) = ctx.trader.feed.store.recorder() {
        r.record_launch(t0, &t);
    }
    ctx.hub.emit(EngineEvent::Token { ts: t0, mint: t.mint.clone(), symbol: t.symbol.clone(), name: t.name.clone(), creator: t.trader_public_key.clone(), mcap_sol: t.market_cap_sol });
    pulse(&ctx, AgentId::MemecoinMonitor, AgentId::ScamShield, format!("New coin {} handed to Scam Shield", t.symbol), &t.mint);
    // every launched coin enters the lifecycle book of the strategy lanes, whatever Scam Shield says below (it still vetoes any entry)
    let explorer_style = ctx.cfg.learning_mode.explorer.style.clone();
    let explorer_on = ctx.trader.lane_enabled(&explorer_style);
    let lanes_on = explorer_on || ctx.cfg.strategies.styles().iter().any(|s| ctx.trader.lane_enabled(s));
    if lanes_on {
        life_register(&ctx, &t, t0, ShieldVerdict::Pending, t0 + (ctx.cfg.strategies.watch_max_minutes as i64 + 1) * 60_000);
    }
    ctx.checking.fetch_add(1, Ordering::Relaxed);

    // Stage A: cheap, no network
    let a = decide(ctx.shield.stage_a(&t));
    record(&ctx, &t, "cheap-prefilter", &a);
    if let Some(b) = &a.block {
        // only soft rules (a copycat name, a thin launch buy, missing metadata): the paper explorer may still take the coin, so it is kept
        let hard = a.results.iter().find(|r| r.blocks() && crate::curriculum::is_hard_code(&r.code));
        if explorer_on && hard.is_none() {
            ctx.trader.hold_feed(&t.mint, &t.bonding_curve_key);
            life_set_verdict(&ctx, &t.mint, ShieldVerdict::SoftA(b.code.clone()));
        } else {
            life_set_verdict(&ctx, &t.mint, ShieldVerdict::Blocked(hard.map(|h| h.code.clone()).unwrap_or_else(|| b.code.clone())));
        }
        ctx.checking.fetch_sub(1, Ordering::Relaxed);
        return;
    }
    // the lifecycle book keeps the coin's trades for its whole life (in per-curve mode this holds its curve subscription)
    if lanes_on {
        ctx.trader.hold_feed(&t.mint, &t.bonding_curve_key);
    }

    // Start collecting trades right away so the chain checks and the observation share the same data.
    ctx.trader.hold_feed(&t.mint, &t.bonding_curve_key);
    // RugCheck runs in parallel from now on (retrying a busy or not-yet-indexed API); it is judged during the watch.
    let rug = ctx.shield.start_rugcheck(&t.mint);

    // The chain checks cost node calls (and so Helius credits). Most launches never trade at all: wait until the coin shows a few
    // trades before spending them. A coin that is still quiet when the watch ends is left to the lifecycle book, which runs the
    // checks (once, lazily) the moment a lane or the explorer wants it.
    let min_trades = chain_check_min_trades(ctx.trader.credit_level());
    let watch_end = t0 + ctx.cfg.entry.min_age_seconds as i64 * 1000;
    while (ctx.trader.feed.store.life_light(&t.mint, now_ms()).map(|l| l.trades).unwrap_or(0) as u64) < min_trades as u64 {
        if now_ms() >= watch_end {
            ctx.checking.fetch_sub(1, Ordering::Relaxed);
            life_set_verdict(&ctx, &t.mint, ShieldVerdict::Unchecked);
            let now = now_ms();
            let n = ctx.trader.feed.store.life_light(&t.mint, now).map(|l| l.trades).unwrap_or(0);
            ctx.db.insert_decision(&DecisionRow { ts: now, mint: t.mint.clone(), symbol: t.symbol.clone(), stage: "observation".into(), outcome: "block".into(), reason: "QUIET".into(), detail: format!("Only {n} trade(s) in the first {} s (needs {min_trades} before the chain checks are made). The checks run later if a lane wants the coin.", (now - t0) / 1000), verdict: String::new() });
            ctx.db.insert_score(now, &t.mint, &t.symbol, 0.0, false, &["Quiet coin".to_string()], n as u32, 0);
            ctx.trader.release_feed(&t.mint);
            return;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }

    // Stage B: chain checks (bounded concurrency; waiting too long counts as an undecided required check). When the node could not be
    // asked (busy, rate limited), the same checks are tried again a few times before the coin is called undecided.
    let mut tries = 0;
    let (b, mut facts): (Decision, ChainFacts) = loop {
        tries += 1;
        let (d, f) = match tokio::time::timeout(Duration::from_secs(8), ctx.chain_slots.acquire()).await {
            Ok(Ok(_p)) => {
                let (res, facts) = ctx.shield.stage_b(&t).await;
                (decide(res), facts)
            }
            _ => {
                let r = crate::shield::rules::CheckResult::block("backlog", "BACKLOG", "Too many coins were being checked at once; this one was skipped.");
                (decide(vec![r]), ChainFacts::default())
            }
        };
        if tries < CHAIN_TRIES && chain_needs_retry(&d.results) {
            tokio::time::sleep(Duration::from_millis(chain_retry_gap_ms() as u64)).await;
            continue;
        }
        break (d, f);
    };
    let node_down = chain_needs_retry(&b.results);
    ctx.checking.fetch_sub(1, Ordering::Relaxed);
    facts.rug = Some(rug);
    // what the offline replay needs to judge the launch group the way the live engine does
    if let Some(r) = ctx.trader.feed.store.recorder() {
        if let Some(sl) = facts.create_slot {
            r.record_create_slot(now_ms(), &t.mint, sl);
        }
        for lt in &facts.launch_trades {
            r.record_launch_trade(lt);
        }
    }
    if facts.links != crate::shield::rules::SocialLinks::default() {
        ctx.links.lock().unwrap().insert(t.mint.clone(), facts.links.clone());
        ctx.hub.emit(EngineEvent::Links { mint: t.mint.clone(), website: facts.links.website.clone(), twitter: facts.links.twitter.clone(), telegram: facts.links.telegram.clone() });
        // every coin with an X link is remembered (clone ranking, narratives); pages are only opened for coins that pass the checks below
        ctx.xmon.note_coin(&t.mint, &t.symbol, &t.name, &facts.links.twitter, now_ms());
    }
    record(&ctx, &t, "chain", &b);
    // the funder-chain verdict of the creator, as its own row (it feeds the Obsidian coin and trade notes) and, when a serial
    // dead-launcher funder is found, as a Situation note
    if let Some(f) = b.results.iter().find(|r| r.name == "funder") {
        let blocked = f.blocks();
        ctx.db.insert_decision(&DecisionRow { ts: now_ms(), mint: t.mint.clone(), symbol: t.symbol.clone(), stage: "funder".into(), outcome: if blocked { "block" } else { "pass" }.into(), reason: if blocked { f.code.clone() } else { String::new() }, detail: f.detail.clone(), verdict: String::new() });
        if blocked {
            crate::vault::situation(&ctx.db, now_ms(), "funder-serial-dead", &format!("Serial dead-launcher funder behind {}", t.symbol), &format!("{} {}", t.symbol, f.detail), &t.mint);
        }
    }
    match &b.block {
        Some(blk) if blk.code == "BACKLOG" => life_set_verdict(&ctx, &t.mint, ShieldVerdict::Unchecked),
        // the node could not be asked on any of the tries: undecided, checked again by whichever lane wants the coin (never an entry before then)
        Some(_) if node_down => life_set_verdict(&ctx, &t.mint, ShieldVerdict::Unchecked),
        Some(blk) => {
            let hard = b.results.iter().find(|r| r.blocks() && crate::curriculum::is_hard_code(&r.code));
            if explorer_on && hard.is_none() {
                life_set_verdict(&ctx, &t.mint, ShieldVerdict::Soft(blk.code.clone(), Box::new(facts.clone())));
            } else {
                life_set_verdict(&ctx, &t.mint, ShieldVerdict::Blocked(hard.map(|h| h.code.clone()).unwrap_or_else(|| blk.code.clone())));
            }
        }
        None => life_set_verdict(&ctx, &t.mint, ShieldVerdict::Passed(Box::new(facts.clone()))),
    }
    if b.block.is_some() {
        ctx.trader.release_feed(&t.mint);
        return;
    }
    // passed the cheap prefilter and the chain checks and has an X link: ask the extension to read it, while the 60 s watch runs
    if !facts.links.twitter.is_empty() {
        let n = ctx.xmon.queue_coin(&t.mint, now_ms());
        if n > 0 {
            pulse(&ctx, AgentId::TokenPicker, AgentId::XMonitor, format!("{}: {} X page(s) queued for the extension", t.symbol, n), &t.mint);
        }
    }
    pulse(&ctx, AgentId::ScamShield, AgentId::TokenPicker, format!("Clean coin {} handed to Token Picker", t.symbol), &t.mint);
    // the paper-only deep-curve sprint lane watches the same coin from its first seconds (it enters long before the 60 s window ends)
    if ctx.cfg.sprint.enabled && ctx.trader.lane(&ctx.cfg.sprint.style).is_some() {
        tokio::spawn(sprint_watch(ctx.clone(), t.clone(), t0, facts.clone()));
    }
    // the slow paper-only strategy lanes (SPEC 6d) follow the coin through the lifecycle book (`life_loop`) for up to `watchMaxMinutes`
    observe_and_trade(ctx, t, t0, facts).await;
}

/// Wait out the observation window while RugCheck's request runs in parallel. When its report arrives it is judged
/// at once: a block ends the watch early (returns the decision, already recorded).
async fn watch_window(ctx: &Ctx, t: &FeedMsg, facts: &mut ChainFacts, wait_ms: u64) -> Option<Decision> {
    let end = tokio::time::Instant::now() + Duration::from_millis(wait_ms);
    let Some(mut rx) = facts.rug.clone() else {
        tokio::time::sleep_until(end).await;
        return None;
    };
    loop {
        if let Some(d) = ctx.shield.judge_report_if_ready(t, facts) {
            record(ctx, t, "rugcheck", &d);
            if d.block.is_some() {
                return Some(d);
            }
        }
        let settled = facts.rug_done.is_some() || matches!(rx.borrow().outcome, RugOutcome::Unavailable(_));
        if settled {
            tokio::time::sleep_until(end).await;
            return None;
        }
        tokio::select! {
            _ = tokio::time::sleep_until(end) => return None,
            r = rx.changed() => { if r.is_err() { tokio::time::sleep_until(end).await; return None; } }
        }
    }
}

/// Observation window, score, pre-buy checks, then the entry rule of each lane. Shared by live and replay runs.
pub async fn observe_and_trade(ctx: Arc<Ctx>, t: FeedMsg, t0: i64, mut facts: ChainFacts) {
    // Observation window
    ctx.observing.fetch_add(1, Ordering::Relaxed);
    let min_age = ctx.cfg.entry.min_age_seconds as i64 * 1000;
    let wait = (t0 + min_age - now_ms()).max(0) as u64;
    // Watch for the window. RugCheck's answer is judged the moment it arrives: a danger flag ends the watch at once.
    if watch_window(&ctx, &t, &mut facts, wait).await.is_some() {
        ctx.observing.fetch_sub(1, Ordering::Relaxed);
        ctx.trader.release_feed(&t.mint);
        return;
    }
    let now = now_ms();
    let age = (now - t0) as f64 / 1000.0;
    let trades = ctx.trader.feed.store.snapshot(&t.mint);
    let launch_price = if t.v_tokens_in_bonding_curve > 0.0 { t.v_sol_in_bonding_curve / t.v_tokens_in_bonding_curve } else { 0.0 };
    let obs = picker::observe(&trades, &t.trader_public_key, t.initial_buy, launch_price, (t.v_sol_in_bonding_curve - 30.0).max(0.0), age, now);
    // The main lane may run on learned thresholds (applied changes). The shadow lane runs a candidate change, if a test is on.
    let main_t = ctx.trader.lane_tuned("momentum");
    let mcfg = &main_t.cfg;
    // X Monitor: whatever the extension has read by now. Not ready, failed or stale means "unknown": no points and no block.
    let xe = ctx.xmon.evaluate(&t.mint, now);
    // launch metadata and the creator's record (SPEC 6g): a bounded boost on the score, a block for a bad creator, a skip for a serial launcher
    let lm = launch_and_creator_with(&ctx, &t, &facts.links, now, &mcfg.launch_boost, &mcfg.deployers);
    // a followed X account named this coin: up to 6 more points, logged, and never enough to carry the coin alone (SPEC 4e-2)
    let thesis = ctx.thesis.for_mint(&t.mint, ctx.cfg.x_monitor.follow.boost_max);
    let tpts = thesis.as_ref().map(|k| k.points).unwrap_or(0.0);
    let sc = picker::with_boosts(picker::score_with(&obs, mcfg, &main_t.weights), lm.points(), tpts, &xe, mcfg.observation.min_score);
    if let Some(k) = &thesis {
        ctx.db.insert_decision(&DecisionRow { ts: now, mint: t.mint.clone(), symbol: t.symbol.clone(), stage: "thesis-boost".into(), outcome: "pass".into(), reason: String::new(), detail: format!("@{} named the coin {} s before the score: +{:.1} points (score {:.1}, picked {}). {}", k.handle, ((now - k.post_ms) / 1000).max(0), k.points, sc.score, sc.picked, k.post_url), verdict: String::new() });
    }
    let shadow_sc = if ctx.trader.shadow_active() {
        let st = ctx.trader.lane_tuned(learning::SHADOW_LANE);
        let slm = launch_and_creator_with(&ctx, &t, &facts.links, now, &st.cfg.launch_boost, &st.cfg.deployers);
        Some(picker::with_boosts(picker::score_with(&obs, &st.cfg, &st.weights), slm.points(), tpts, &xe, st.cfg.observation.min_score))
    } else {
        None
    };
    if !matches!(xe.status, crate::xmon::score::XStatus::NoLink | crate::xmon::score::XStatus::Off) {
        let blocked = xe.is_blocked();
        ctx.db.insert_decision(&DecisionRow { ts: now, mint: t.mint.clone(), symbol: t.symbol.clone(), stage: "x-monitor".into(), outcome: if blocked { "block" } else { "pass" }.into(), reason: if blocked { "X_BLOCK".into() } else { String::new() }, detail: crate::xmon::XMon::log_for(&xe).summary(), verdict: String::new() });
        if xe.status == crate::xmon::score::XStatus::Ready || blocked {
            ctx.hub.emit(EngineEvent::Pulse { from: AgentId::XMonitor, to: AgentId::TokenPicker, text: format!("{}: X community {}", t.symbol, if blocked { "blocked".to_string() } else { format!("{:.0} (+{} points)", xe.score, xe.points) }) });
        }
    }

    // numbers for the strategy lanes (second wave, breakout, early crowd, smart wallets), logged for EVERY scored coin so the lanes can be tuned later
    {
        let bad = creator_reputation(&ctx, &t.trader_public_key);
        let info = crate::strategies::CoinInfo { t0, creator: &t.trader_public_key, launch_price, launch_trades: &facts.launch_trades, create_slot: facts.create_slot, has_telegram: !facts.links.telegram.is_empty(), creator_bad: bad.as_deref(), ..Default::default() };
        let f = crate::strategies::features(&trades, &info, now, &ctx.cfg.strategies.breakout);
        ctx.db.insert_decision(&DecisionRow { ts: now, mint: t.mint.clone(), symbol: t.symbol.clone(), stage: "lane-features".into(), outcome: "pass".into(), reason: String::new(), detail: serde_json::to_string(&f).unwrap_or_default(), verdict: String::new() });
        // launch metadata, the creator's tier and the serial-launch count, logged for EVERY coin that reaches the end of the watch (SPEC 6g)
        let meta_json = serde_json::json!({ "telegram": lm.facts.telegram, "socials": lm.facts.socials, "initMcapSol": lm.facts.init_mcap_sol, "launchBoost": lm.boost.points, "deployerTier": lm.dep.tier.name(), "deployerBuilding": lm.dep.building, "deployerBoost": lm.dep.boost_points, "creatorLaunches": lm.dep.stats.launches, "creatorBonds": lm.dep.stats.bonds, "creatorLaunches1h": lm.dep.serial_other, "serialSkip": lm.dep.serial_skip.is_some(), "block": lm.dep.block.is_some() });
        ctx.db.insert_decision(&DecisionRow { ts: now, mint: t.mint.clone(), symbol: t.symbol.clone(), stage: "launch-meta".into(), outcome: if creator_rule_block(&lm).is_some() { "block" } else { "pass" }.into(), reason: if lm.dep.block.is_some() { "DEPLOYER_BLOCK".into() } else if lm.dep.serial_skip.is_some() { "SERIAL_LAUNCHER".into() } else { String::new() }, detail: meta_json.to_string(), verdict: String::new() });
        // Block-0 fee impact: the first buy slot and the creation-block buyers' share, logged now so before and after Dec 4 2026 can be compared
        crate::block0::observe(&ctx.db, &ctx.cfg.block0, &t, &trades, &facts, now);
    }

    // serial rugger bookkeeping and "seen trending"
    let peak = trades.iter().map(|x| x.mcap_sol()).fold(0.0, f64::max);
    if should_blacklist_creator(peak, obs.mcap_sol, age) && obs.mcap_sol > 0.0 {
        ctx.db.blacklist_creator(&t.trader_public_key, &format!("{} fell over 70% from its peak within {age:.0} s", t.symbol), now);
    }
    if obs.mcap_sol >= ctx.cfg.feed.min_market_cap_sol {
        ctx.db.mark_trending(&t.mint);
    }

    // Graded launch-slot check (SPEC 7b): measured and logged for EVERY coin that reaches the end of the watch, so we can see what
    // really blocks. It blocks the buy only above the limits in `filters.graded`.
    let (_launch_exp, grade_res) = ctx.shield.launch_grade(&t.trader_public_key, &trades, &facts, ctx.trader.current_curve(&t.mint));
    ctx.db.insert_decision(&DecisionRow { ts: now, mint: t.mint.clone(), symbol: t.symbol.clone(), stage: "launch-grade".into(), outcome: if grade_res.blocks() { "block" } else { "pass" }.into(), reason: if grade_res.blocks() { grade_res.code.clone() } else { String::new() }, detail: grade_res.detail.clone(), verdict: String::new() });
    // Graded signals from traders' stated rules (SPEC 7d): measured and logged for EVERY coin; only the ones marked block can stop a buy.
    let sigs = coin_signals(&ctx, &t, &trades, &facts, t0, now);
    let sig_block = crate::signals::first_block(&sigs);
    if !sigs.is_empty() {
        ctx.db.insert_decision(&DecisionRow { ts: now, mint: t.mint.clone(), symbol: t.symbol.clone(), stage: "signals".into(), outcome: if sig_block.is_some() { "block" } else { "pass" }.into(), reason: sig_block.as_ref().map(|b| b.0.clone()).unwrap_or_default(), detail: crate::signals::detail_json(&sigs), verdict: String::new() });
    }
    // how the coin ended the watch: the funder-chain reputation learns from it (SPEC 7c). Only when the feed is really delivering
    // trades, so a dead feed cannot mark every coin dead.
    if obs.mcap_sol > 0.0 || ctx.trader.feed.stats.trades_within(now, 120_000) > 0 {
        let launch_mcap = if t.market_cap_sol > 0.0 { t.market_cap_sol } else { crate::pump::mcap_sol(t.v_sol_in_bonding_curve, t.v_tokens_in_bonding_curve) };
        ctx.db.outcome_put(&t.mint, &t.trader_public_key, now, crate::funder::launch_died(peak, obs.mcap_sol, launch_mcap, obs.unique_buyers), peak, obs.mcap_sol, obs.unique_buyers);
    }

    let mut gates = sc.gates.clone();
    let mut picked = sc.picked;
    // The paper variant (dip-40pct) shares the observation gate (score) but not the momentum entry gates.
    let mut dip_eligible = picker::dip_ok(&sc, ctx.cfg.observation.min_score) && obs.dev_sold_pct <= 0.0;
    let mut shadow_picked = shadow_sc.as_ref().map(|s| s.picked).unwrap_or(false);
    if (picked || dip_eligible || shadow_picked) && ctx.mon.no_buys() {
        gates.push("feed down: no buys".into());
        picked = false;
        dip_eligible = false;
        shadow_picked = false;
    }
    // the holder balance and funding signals cost node calls: only a coin that a lane would really buy gets them
    let mut sig_block = sig_block;
    if sig_block.is_none() && (picked || dip_eligible || shadow_picked) {
        sig_block = crate::signals::first_block(&coin_signals_at_decision(&ctx, &t, &trades, &facts, t0, now).await);
    }
    if let Some((code, text)) = &sig_block {
        if picked || dip_eligible || shadow_picked {
            gates.push(format!("Scam Shield signal: {code} ({text})"));
        }
        picked = false;
        dip_eligible = false;
        shadow_picked = false;
    }
    if let Some(why) = creator_rule_block(&lm) {
        if picked || dip_eligible || shadow_picked {
            gates.push(format!("Creator rule: {why}"));
        }
        picked = false;
        dip_eligible = false;
        shadow_picked = false;
    }
    if (picked || dip_eligible || shadow_picked) && grade_res.blocks() {
        gates.push(format!("Scam Shield pre-buy: {}", grade_res.code));
        picked = false;
        dip_eligible = false;
        shadow_picked = false;
    }
    if picked || dip_eligible || shadow_picked {
        let d = decide(ctx.shield.pre_buy_with(&trades, &facts, main_t.cfg.filters.wash_min_buyers_60s).into_iter().collect());
        record(&ctx, &t, "pre-buy", &d);
        if d.block.is_some() {
            picked = false;
            dip_eligible = false;
            shadow_picked = false;
            gates.push(format!("Scam Shield pre-buy: {}", d.block.as_ref().map(|b| b.code.clone()).unwrap_or_default()));
        }
    }

    if picked || shadow_picked {
        // momentum lanes only (main and shadow): chase risk and falling knife (the dip-40pct lane is not affected)
        let d = decide(ctx.shield.pre_buy_momentum(&t, obs.mcap_sol, peak).into_iter().collect());
        if picked {
            record(&ctx, &t, "pre-buy", &d);
        }
        if let Some(b) = &d.block {
            if picked {
                gates.push(format!("Scam Shield pre-buy: {}", b.code));
            }
            picked = false;
            shadow_picked = false;
        }
    }
    // RugCheck verdict for a coin that would otherwise be picked: its report, or (no answer) our own on-chain checks at half size.
    let mut size_factor = 1.0;
    if picked || dip_eligible || shadow_picked {
        let (gate, recs) = ctx.shield.rug_gate(&t, &mut facts).await;
        for (stage, d) in &recs {
            record(&ctx, &t, stage, d);
        }
        match gate {
            RugGate::Full => {}
            RugGate::Half => {
                size_factor = FALLBACK_SIZE_FACTOR;
                ctx.hub.emit(EngineEvent::Activity { ts: now_ms(), agent: AgentId::ScamShield, text: format!("{}: {RUG_FALLBACK_NOTE}. If bought, half size.", t.symbol), mint: Some(t.mint.clone()), source_url: ctx.source_for(&t.mint) });
            }
            RugGate::Block(code) => {
                picked = false;
                dip_eligible = false;
                shadow_picked = false;
                gates.push(format!("Scam Shield: RugCheck / on-chain check ({code})"));
            }
        }
    }
    let mut blocked_by = gates.first().cloned().unwrap_or_default();
    if blocked_by.is_empty() && sc.score < mcfg.observation.min_score {
        blocked_by = format!("score below {}", mcfg.observation.min_score);
    }

    let now = now_ms();
    ctx.hub.emit(EngineEvent::Score {
        ts: now,
        mint: t.mint.clone(),
        symbol: t.symbol.clone(),
        score: sc.score,
        min_score: mcfg.observation.min_score,
        picked,
        buyers: obs.unique_buyers,
        buys: obs.buys,
        sells: obs.sells,
        ratio: obs.ratio,
        price_change_pct: obs.price_change_pct,
        curve_sol: obs.curve_sol,
        mcap_sol: obs.mcap_sol,
        gates: gates.clone(),
    });
    let reason = if picked { String::new() } else if sc.score < mcfg.observation.min_score { "LOW_SCORE".to_string() } else { "GATE".to_string() };
    // the five parts are always written, so a low score can be read: which part gave how many points
    let parts_txt = sc.parts.iter().map(|(n, v)| format!("{n} {v:.0}")).collect::<Vec<_>>().join(", ");
    let detail = if picked {
        format!("Score {:.1} (needs {}). All entry gates hold. Parts: {parts_txt}. Wallets {}, trades {}.", sc.score, mcfg.observation.min_score, obs.wallets, obs.buys + obs.sells)
    } else {
        format!("Score {:.1} (needs {}). {} Parts: {parts_txt}. Wallets {}, trades {}.", sc.score, mcfg.observation.min_score, gates.join("; "), obs.wallets, obs.buys + obs.sells)
    };
    ctx.db.insert_decision(&DecisionRow { ts: now, mint: t.mint.clone(), symbol: t.symbol.clone(), stage: "observation".into(), outcome: if picked { "pass" } else { "block" }.into(), reason, detail: detail.clone(), verdict: String::new() });
    ctx.hub.emit(EngineEvent::Decision { ts: now, agent: AgentId::TokenPicker, text: format!("{}: {detail}", t.symbol) });
    ctx.hub.emit(EngineEvent::Activity { ts: now, agent: AgentId::TokenPicker, text: format!("Scored {} at {:.1}{}", t.symbol, sc.score, if picked { ": picked" } else { "" }), mint: Some(t.mint.clone()), source_url: ctx.source_for(&t.mint) });
    ctx.observing.fetch_sub(1, Ordering::Relaxed);
    let gate_labels: Vec<String> = {
        let mut v: Vec<String> = gates.iter().map(|g| picker::gate_label(g).to_string()).collect();
        if v.is_empty() && !picked && sc.score < mcfg.observation.min_score {
            v.push(picker::gate_label("score below").to_string());
        }
        v.dedup();
        v
    };
    ctx.db.insert_score(now, &t.mint, &t.symbol, sc.score, picked, &gate_labels, trades.len() as u32, obs.unique_buyers);
    let rejected_why = (!picked && !dip_eligible).then(|| if blocked_by.is_empty() { "not picked".to_string() } else { blocked_by.clone() });
    let mut features = EntryFeatures { score: sc.score, buyers: obs.unique_buyers, buys: obs.buys, sells: obs.sells, ratio: obs.ratio, curve_sol: obs.curve_sol, age_seconds: age, mcap_sol: obs.mcap_sol, picked_ms: now, source_url: ctx.source_for(&t.mint).unwrap_or_default(), x_community: Some(crate::xmon::XLog::from(&xe)), ..Default::default() };
    launch_features(&lm, &mut features);
    if let Some(why) = rejected_why {
        // learning only: what this coin would have done with the standard exit. It is never bought.
        let (_, x) = ctx.trader.lm_vector(&t.mint, &t.trader_public_key, &features, ctx.trader.market_mode().name(), now);
        let coin = crate::labels::Coin { mint: t.mint.clone(), symbol: t.symbol.clone(), creator: t.trader_public_key.clone(), curve: t.bonding_curve_key.clone() };
        ctx.trader.label_rejected(coin, &why, &x);
    }
    thesis_features(thesis.as_ref(), &mut features, now);
    let pick = Pick { mint: t.mint.clone(), symbol: t.symbol.clone(), creator: t.trader_public_key.clone(), curve_key: t.bonding_curve_key.clone(), score: sc.score, features, size_factor };
    // A coin that scored high and was still not bought is a "missed coin": watch what it did for 5 minutes.
    if sc.score >= MISSED_MIN_SCORE && !picked {
        ctx.trader.hold_feed(&t.mint, &t.bonding_curve_key);
        let base = trades.iter().max_by_key(|x| (x.slot, x.recv_ms)).map(|x| x.price()).unwrap_or(0.0);
        tokio::spawn(missed_watch(ctx.clone(), t.mint.clone(), t.symbol.clone(), sc.score, blocked_by.clone(), base, now));
    }
    if shadow_picked {
        let (tr, pk) = (ctx.trader.clone(), Pick { score: shadow_sc.as_ref().map(|s| s.score).unwrap_or(sc.score), ..pick_clone(&pick) });
        ctx.trader.hold_feed(&t.mint, &t.bonding_curve_key);
        tokio::spawn(async move {
            let _ = tr.try_enter(learning::SHADOW_LANE, &pk).await;
            tr.release_feed(&pk.mint);
        });
    }
    if dip_eligible {
        ctx.trader.hold_feed(&t.mint, &t.bonding_curve_key);
        tokio::spawn(dip_watch(ctx.clone(), pick_clone(&pick), t0));
    }
    if picked {
        ctx.picked.fetch_add(1, Ordering::Relaxed);
        pulse(&ctx, AgentId::TokenPicker, AgentId::Executor, format!("Pick {} (score {:.0}) handed to Executor", t.symbol, sc.score), &t.mint);
        status(&ctx.hub, AgentId::Executor, StatusColor::Amber, format!("Pick received: {}, buying on paper", t.symbol));
        let _ = ctx.trader.try_enter("momentum", &pick).await;
    }
    ctx.trader.release_feed(&t.mint);
}

/// The deep-curve sprint lane (SPEC 6c, paper only). Watches a coin once per second for up to 150 s and enters when `sprint::why_not`
/// has nothing to say and Scam Shield (pre-buy checks, RugCheck or the on-chain fallback, X Monitor) agrees. One entry per coin.
/// Every coin that reached the sprint window but was not entered gets one decision row (stage `sprint`) with the closest set of
/// reasons, so the lane's real blockers are visible.
async fn sprint_watch(ctx: Arc<Ctx>, t: FeedMsg, t0: i64, facts: ChainFacts) {
    sprint_watch_with(ctx, t, t0, facts, 1000, 150_000).await;
}

async fn sprint_watch_with(ctx: Arc<Ctx>, t: FeedMsg, t0: i64, mut facts: ChainFacts, tick_ms: u64, max_ms: i64) {
    let sp = ctx.cfg.sprint.clone();
    let style = sp.style.clone();
    ctx.trader.hold_feed(&t.mint, &t.bonding_curve_key);
    let launch_price = if t.v_tokens_in_bonding_curve > 0.0 { t.v_sol_in_bonding_curve / t.v_tokens_in_bonding_curve } else { 0.0 };
    let mut closest: Option<Vec<String>> = None;
    let mut reached_window = false;
    let mut entered = false;
    let mut why_stop = String::new();
    loop {
        tokio::time::sleep(Duration::from_millis(tick_ms)).await;
        let now = now_ms();
        if now - t0 >= max_ms {
            break;
        }
        if ctx.mon.no_buys() || ctx.trader.is_killed() || ctx.trader.is_updating() {
            why_stop = "feed down or trading stopped".into();
            break;
        }
        let trades = ctx.trader.feed.store.snapshot(&t.mint);
        let Some(last) = trades.iter().max_by_key(|x| (x.slot, x.recv_ms)).cloned() else { continue };
        let create_slot = facts.create_slot;
        let age_slots = create_slot.map(|c| last.slot.saturating_sub(c));
        if sprint::window_over(&sp, age_slots, last.real_sol) {
            why_stop = if last.real_sol > sp.real_sol_max { format!("curve already holds {:.1} SOL", last.real_sol) } else { "past the age window".into() };
            break;
        }
        let curve = Some(crate::curve::Curve { v_sol: last.v_sol, v_tokens: last.v_tokens, real_sol: last.real_sol });
        let (exposure, _) = ctx.shield.launch_grade(&t.trader_public_key, &trades, &facts, curve);
        let mut all = facts.launch_trades.clone();
        all.extend(trades.iter().cloned());
        let inputs = sprint::Inputs {
            age_slots,
            real_sol: last.real_sol,
            buyers: sprint::distinct_buyers(&all),
            exposure: &exposure,
            creator_sold: trades.iter().any(|x| !x.is_buy && x.user == t.trader_public_key),
            excluded_type: trades.iter().any(|x| x.mayhem || x.non_sol_quote),
            open_in_lane: ctx.trader.lane_open(&style),
        };
        let why = sprint::why_not(&sp, &inputs);
        if last.real_sol >= sp.real_sol_min {
            reached_window = true;
        }
        if !why.is_empty() {
            if reached_window && closest.as_ref().map(|c| why.len() < c.len()).unwrap_or(true) {
                closest = Some(why);
            }
            continue;
        }
        // every sprint rule holds: Scam Shield has the last word
        let d = decide(ctx.shield.pre_buy(&trades, &facts).into_iter().collect());
        if let Some(b) = &d.block {
            closest = Some(vec![format!("Scam Shield pre-buy: {}", b.code)]);
            break;
        }
        let (gate, recs) = ctx.shield.rug_gate(&t, &mut facts).await;
        for (stage, dd) in &recs {
            record(&ctx, &t, stage, dd);
        }
        let size_factor = match gate {
            RugGate::Full => 1.0,
            RugGate::Half => FALLBACK_SIZE_FACTOR,
            RugGate::Block(code) => {
                closest = Some(vec![format!("Scam Shield: RugCheck / on-chain check ({code})")]);
                break;
            }
        };
        let xe = ctx.xmon.evaluate(&t.mint, now);
        if xe.is_blocked() {
            closest = Some(vec![format!("X Monitor block: {}", xe.blocks.first().cloned().unwrap_or_default())]);
            break;
        }
        let age_secs = (now - t0) as f64 / 1000.0;
        let obs = picker::observe(&trades, &t.trader_public_key, t.initial_buy, launch_price, 0.0, age_secs, now);
        let features = EntryFeatures { score: 0.0, buyers: obs.unique_buyers, buys: obs.buys, sells: obs.sells, ratio: obs.ratio, curve_sol: obs.curve_sol, age_seconds: age_secs, mcap_sol: obs.mcap_sol, picked_ms: now, source_url: ctx.source_for(&t.mint).unwrap_or_default(), x_community: Some(crate::xmon::XLog::from(&xe)), ..Default::default() };
        let pick = Pick { mint: t.mint.clone(), symbol: t.symbol.clone(), creator: t.trader_public_key.clone(), curve_key: t.bonding_curve_key.clone(), score: 0.0, features, size_factor };
        let detail = format!("Sprint entry: {:.1} SOL in the curve, {} slots old, {} buyer wallets. {}", last.real_sol, age_slots.unwrap_or(0), inputs.buyers, exposure.summary());
        ctx.db.insert_decision(&DecisionRow { ts: now, mint: t.mint.clone(), symbol: t.symbol.clone(), stage: "sprint".into(), outcome: "pass".into(), reason: String::new(), detail: detail.clone(), verdict: String::new() });
        ctx.hub.log(format!("TRADE[{style}] {} {detail}", t.symbol));
        pulse(&ctx, AgentId::TokenPicker, AgentId::Executor, format!("Sprint pick {} ({:.0} SOL deep) handed to Executor", t.symbol, last.real_sol), &t.mint);
        entered = ctx.trader.try_enter(&style, &pick).await.is_ok();
        break;
    }
    if !entered && reached_window {
        let why = closest.unwrap_or_else(|| vec![if why_stop.is_empty() { "window closed".to_string() } else { why_stop }]);
        let now = now_ms();
        ctx.db.insert_decision(&DecisionRow { ts: now, mint: t.mint.clone(), symbol: t.symbol.clone(), stage: "sprint".into(), outcome: "block".into(), reason: "SPRINT_GATE".into(), detail: format!("Reached the sprint window but was not entered: {}", why.join("; ")), verdict: String::new() });
    }
    ctx.trader.release_feed(&t.mint);
}

/// The paper-only strategy lanes (SPEC 6d: grad-confirm, early-crowd, breakout, second-wave). One watcher per coin runs every lane once a
/// second with the same pure rules the backtester uses (`strategies::verdict_for`). A lane that says "enter" still needs the shared
/// Scam Shield veto: the graded launch-slot check (insiders and the creation block), the pre-buy rules (bundles, wash volume, mayhem
/// and non-SOL coins), RugCheck or the on-chain fallback, and X Monitor. Each lane enters at most once per coin; every lane that
/// finishes without entering leaves one decision row (stage `lane:<name>`) with its reason.
fn creator_reputation(ctx: &Ctx, creator: &str) -> Option<String> {
    if let Some(r) = ctx.db.blacklist_reason(creator) {
        return Some(format!("on the blacklist ({r})"));
    }
    let (launches, dead) = ctx.db.creator_outcomes(creator);
    if launches >= 2 && dead as f64 / launches as f64 >= 0.8 {
        return Some(format!("{dead} of {launches} earlier launches died"));
    }
    None
}

/// Most coins the lifecycle book holds at once.
const MAX_LIFE_COINS: usize = 4000;

fn life_register(ctx: &Ctx, t: &FeedMsg, t0: i64, shield: ShieldVerdict, until: i64) {
    ctx.trader.metas.register(&t.mint, &t.symbol, &t.name, t0);
    let explore_at = ctx.trader.learner.cur.draw_entry_ms();
    let mut g = ctx.life.lock().unwrap();
    if g.len() >= MAX_LIFE_COINS && !g.contains_key(&t.mint) {
        // the book is full: the coin that has been in it longest goes (bounded memory)
        if let Some(old) = g.iter().min_by_key(|(_, c)| c.t0).map(|(m, _)| m.clone()) {
            g.remove(&old);
        }
    }
    g.entry(t.mint.clone()).or_insert_with(|| LifeCoin { t: t.clone(), t0, until, shield, done: Default::default(), closest: Default::default(), seen_version: u64::MAX, x_recorded: false, desc_set: false, boost: None, explore_at, explore_done: false, veto_retry: Default::default(), chain_tries: 0, chain_next_ms: 0, explore_tries: 0 });
}

fn life_set_verdict(ctx: &Ctx, mint: &str, v: ShieldVerdict) {
    if let Some(c) = ctx.life.lock().unwrap().get_mut(mint) {
        c.shield = v;
        return;
    }
    // the coin is out of the book for a lifecycle evaluation right now: park the verdict, `life_tick` merges it when the coin goes back
    if let Some(slot) = ctx.life_inflight.lock().unwrap().get_mut(mint) {
        *slot = Some(v);
    }
}

/// The merge `life_tick` does when an evaluated coin goes back into the book: a verdict that arrived meanwhile wins unless the coin is
/// already blocked.
fn merge_parked_verdict(c: &mut LifeCoin, parked: Option<ShieldVerdict>) {
    if let Some(v) = parked {
        if !matches!(c.shield, ShieldVerdict::Blocked(_)) || matches!(v, ShieldVerdict::Blocked(_)) {
            c.shield = v;
        }
    }
}

/// Coins in the lifecycle book right now.
fn life_count(ctx: &Ctx) -> usize {
    ctx.life.lock().unwrap().len() + ctx.life_inflight.lock().unwrap().len()
}

/// Does this coin need an evaluation now? The same conditions `life_eval` uses to return early, so skipping a coin changes nothing.
fn life_due(ctx: &Ctx, styles: &[String], c: &LifeCoin, version: u64, now: i64) -> bool {
    if now >= c.until || matches!(c.shield, ShieldVerdict::Blocked(_)) {
        return true; // it leaves the book
    }
    let age = now - c.t0;
    let explorer_due = !c.explore_done && age >= c.explore_at;
    if matches!(c.shield, ShieldVerdict::Soft(..) | ShieldVerdict::SoftA(_)) {
        return explorer_due || c.explore_done; // only the explorer looks at it
    }
    if explorer_due || version != c.seen_version {
        return true;
    }
    if age % 15_000 < 1000 {
        return true; // the idle check
    }
    let st = &ctx.cfg.strategies;
    let at = c.t0 + age.div_euclid(1000) * 1000;
    styles.iter().any(|s| crate::strategies::is_special_time(s, st, c.t0, at))
}

/// How often the main loop recomputes the day's Scam Shield summary and the funnel (heavy scans of the decisions table).
pub const SLOW_VIEW_MS: i64 = 15_000;

/// A veto that is about the coin's state right now, not about the coin itself: a retry a little later may pass.
fn veto_is_transient(why: &str) -> bool {
    why.starts_with("Scam Shield pre-buy: WASH_VOLUME")
        || why.starts_with("Scam Shield signal")
        || why.contains("RugCheck / on-chain check")
        || why.starts_with("X Monitor block")
        || why.contains("has not finished its checks")
        || why.contains("could not check the coin")
}

pub const VETO_RETRY_GAP_MS: i64 = 15_000;
pub const VETO_RETRY_MAX: u32 = 3;

/// Decides what a veto means for a lane: `Some(next_try_ms)` when the lane should try again later, `None` when the veto is final.
/// Retries only while the watch has at least one more gap left and only a few times (each try repeats the shared checks).
fn veto_retry_at(why: &str, tries: u32, now: i64, until: i64) -> Option<i64> {
    if !veto_is_transient(why) || tries >= VETO_RETRY_MAX || now + VETO_RETRY_GAP_MS >= until {
        return None;
    }
    Some(now + VETO_RETRY_GAP_MS)
}

/// The lifecycle loop: once a second every coin in the book is evaluated by every strategy lane, but only when a new trade arrived
/// (or at a lane's special moment), exactly like the Strategy Lab replay. Dead or graduated coins are evicted from the trade store.
async fn life_loop(ctx: Arc<Ctx>, mut stop: watch::Receiver<bool>) {
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    let mut n = 0u64;
    loop {
        tokio::select! {
            _ = stop.changed() => { if *stop.borrow() { return; } }
            _ = tick.tick() => {}
        }
        let now = now_ms();
        // only the coins that have something to do this second are taken out of the book and evaluated (a new trade, a special moment,
        // the idle check, the explorer's moment, the end of the watch): at thousands of coins a second this is the CPU that matters
        let mints: Vec<String> = {
            let styles = ctx.cfg.strategies.styles(); // once a second, not once per coin
            let g = ctx.life.lock().unwrap();
            g.iter().filter(|(m, c)| life_due(&ctx, &styles, c, ctx.trader.feed.store.life_version(m).unwrap_or(0), now)).map(|(m, _)| m.clone()).collect()
        };
        for m in mints {
            life_tick(&ctx, &m, now).await;
        }
        n += 1;
        if n % 5 == 0 {
            watch_tick(&ctx, now);
        }
        if n % 10 == 0 {
            // per-coin side tables follow the book: a coin that left it takes its links with it
            {
                let live = ctx.life.lock().unwrap();
                let mut l = ctx.links.lock().unwrap();
                if l.len() > 500 {
                    l.retain(|m, _| live.contains_key(m));
                }
            }
            near_miss_tick(&ctx, now);
            let (_, gone) = ctx.trader.feed.store.evict_collect(now);
            if !gone.is_empty() && !ctx.trader.replay {
                // what each dropped coin reached: the trench history behind the market mode
                crate::market_mode::trench_put(&ctx.db, &gone, now);
            }
        }
    }
}


/// Which coins are in the book and not worth their stream: the coins that never got going, and, when the stream is carrying more data
/// than the daily Helius budget pays for, the least promising ones, until the stream fits. A dropped coin loses its curve subscription
/// (an open position keeps its own). Called every 5 seconds.
fn watch_tick(ctx: &Ctx, now: i64) {
    let stats = &ctx.trader.feed.stats;
    let meter = &stats.meter;
    let level = meter.refresh(now);
    // coins that never got going: none after 2.5 minutes with one trade or fewer (a tighter bar when credits are short)
    let (after_ms, max_trades): (i64, u64) = match level {
        crate::credits::Level::Normal => (150_000, 1),
        crate::credits::Level::Saving => (90_000, 3),
        crate::credits::Level::Minimum => (60_000, 6),
    };
    let mut rows: Vec<(String, u64, u64)> = vec![]; // (mint, buyers, trades) of the coins old enough to judge
    {
        let g = ctx.life.lock().unwrap();
        for (m, c) in g.iter() {
            if now - c.t0 < after_ms.min(60_000) {
                continue;
            }
            let (buyers, trades) = ctx.trader.feed.store.life_light(m, now).map(|l| (l.unique_buyers as u64, l.trades)).unwrap_or((0, 0));
            rows.push((m.clone(), buyers, trades));
        }
    }
    let mut drop: Vec<String> = vec![];
    for (m, _, trades) in &rows {
        let age = ctx.life.lock().unwrap().get(m).map(|c| now - c.t0).unwrap_or(0);
        if age >= after_ms && *trades <= max_trades {
            drop.push(m.clone());
        }
    }
    // the stream's own budget: 70% of the day's credits go to stream data, the rest to node calls
    let budget_bps = meter.budget() * 0.7 / crate::credits::CREDITS_PER_MB * 1e6 / 86_400.0;
    let measured = stats.bytes_per_sec(now);
    let book = ctx.life.lock().unwrap().len();
    let mut cap = usize::MAX;
    if measured > budget_bps && book > 0 {
        cap = ((book as f64 * budget_bps / measured * 0.9) as usize).max(MIN_WATCHED);
    }
    match level {
        crate::credits::Level::Saving => cap = cap.min(80),
        crate::credits::Level::Minimum => cap = cap.min(MIN_WATCHED),
        crate::credits::Level::Normal => {}
    }
    if book.saturating_sub(drop.len()) > cap {
        let mut rest: Vec<&(String, u64, u64)> = rows.iter().filter(|r| !drop.contains(&r.0)).collect();
        rest.sort_by_key(|r| (r.1, r.2)); // fewest buyers first
        for r in rest.into_iter().take(book - drop.len() - cap) {
            drop.push(r.0.clone());
        }
    }
    for m in drop {
        let removed = ctx.life.lock().unwrap().remove(&m);
        if let Some(c) = removed {
            ctx.trader.release_feed(&c.t.mint);
            ctx.dropped_watch.fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// The fewest coins the stream keeps watching when the budget is short.
const MIN_WATCHED: usize = 12;

// ------------------------------------------------------------------ market mode and metas (SPEC 6e)

/// Every 10 s: cluster the live coins into themes and metas. Every `marketMode.intervalSecs` (10 minutes): read the market and set the mode.
/// The post-grad-boost lane: detection of the BOOST buy-and-burn and the paper entries and exits, every 2 seconds (SPEC 6g).
async fn boost_loop(ctx: Arc<Ctx>, lane: Arc<crate::boost_lane::BoostLane>, mut stop: watch::Receiver<bool>) {
    let mut tick = tokio::time::interval(Duration::from_secs(2));
    loop {
        tokio::select! {
            _ = stop.changed() => { if *stop.borrow() { return; } }
            _ = tick.tick() => {}
        }
        lane.tick(now_ms(), !ctx.trader.is_killed() && !ctx.trader.is_updating() && ctx.trader.crypto_enabled()).await;
    }
}

async fn market_loop(ctx: Arc<Ctx>, boost: Arc<crate::boost_lane::BoostLane>, mut stop: watch::Receiver<bool>) {
    let mut tick = tokio::time::interval(Duration::from_secs(5));
    let started = now_ms();
    let (mut last_meta, mut last_mode, mut last_insights, mut last_flow, mut last_explore) = (0i64, 0i64, 0i64, 0i64, 0i64);
    loop {
        tokio::select! {
            _ = stop.changed() => { if *stop.borrow() { return; } }
            _ = tick.tick() => {}
        }
        let now = now_ms();
        if now - last_meta >= 10_000 {
            last_meta = now;
            meta_tick(&ctx, now);
        }
        thesis_glue::thesis_tick(&ctx, now);
        if now - last_flow >= 30_000 {
            last_flow = now;
            ctx.hub.emit(EngineEvent::Flow(Box::new(crate::flow::build(&ctx.trader, now))));
        }
        if now - last_explore >= 60_000 && now - started >= 60_000 {
            last_explore = now;
            if ctx.trader.explore_tick(now) > 0 {
                ctx.hub.emit(EngineEvent::Flow(Box::new(crate::flow::build(&ctx.trader, now))));
            }
        }
        if now - last_insights >= 30_000 {
            last_insights = now;
            ctx.hub.emit(EngineEvent::Insights(Box::new(crate::insights::build(&ctx.db, &ctx.cfg, &boost, now))));
        }
        let every = ctx.cfg.market_mode.interval_secs as i64 * 1000;
        if ctx.cfg.market_mode.enabled && ((last_mode == 0 && now - started >= 15_000) || (last_mode > 0 && now - last_mode >= every)) {
            last_mode = now;
            market_tick(&ctx, now).await;
        }
    }
}

fn meta_tick(ctx: &Ctx, now: i64) {
    let cfg = &ctx.cfg.strategies.meta;
    if !cfg.enabled {
        return;
    }
    let window = cfg.window_mins as i64 * 60_000;
    ctx.trader.metas.prune(now - window - 5 * 60_000);
    let stats: std::collections::HashMap<String, crate::meta::CoinEntry> = ctx.trader.feed.store.meta_stats(now, now - window).into_iter().collect();
    let view = ctx.xmon.view(now);
    let xk: std::collections::HashMap<String, String> = view.stories.iter().filter(|s| !s.cluster.is_empty()).map(|s| (s.mint.clone(), s.cluster.clone())).collect();
    let labels: std::collections::HashMap<String, String> = view.narratives.iter().map(|n| (n.key.clone(), n.label.clone())).collect();
    let mut entries = vec![];
    for (mint, symbol, name, desc, t0) in ctx.trader.metas.registered() {
        let Some(st) = stats.get(&mint) else { continue };
        let mut e = st.clone();
        e.symbol = symbol;
        e.name = name;
        e.desc = desc;
        e.t0 = t0;
        e.x_key = xk.get(&mint).cloned();
        entries.push(e);
    }
    let d = crate::meta::detect(cfg, &entries, now, &labels);
    let n = d.metas.iter().filter(|m| m.active).count();
    ctx.trader.metas.store(d, now);
    ctx.hub.emit(EngineEvent::Market(Box::new(market_view(ctx, now))));
    let _ = n;
}

fn market_view(ctx: &Ctx, now: i64) -> crate::market_mode::MarketView {
    let m = ctx.trader.mode_state();
    let c = &ctx.cfg.market_mode;
    let mode = ctx.trader.market_mode();
    crate::market_mode::MarketView {
        ts: now,
        enabled: c.enabled,
        mode,
        since_ms: m.since_ms,
        updated_ms: m.updated_ms,
        points: m.points,
        factors: m.factors,
        size_mult: crate::market_mode::size_mult(c, mode),
        open_mult: if mode == crate::market_mode::Mode::Cold { c.cold_open_mult } else { 1.0 },
        paused_lanes: if mode == crate::market_mode::Mode::Cold { c.cold_paused_lanes.clone() } else { vec![] },
        sol_usd: ctx.trader.sol_usd(),
        metas: ctx.trader.metas.views(),
        demo: false,
    }
}

async fn market_tick(ctx: &Arc<Ctx>, now: i64) {
    let c = &ctx.cfg.market_mode;
    let mut inp = crate::market_mode::Inputs::default();
    // 1. the SOL price: the same feed as the USD numbers, sampled every reading, kept for 8 days
    let mut h24: Option<f64> = None;
    if !ctx.trader.replay {
        if let Some((price, ch)) = fetch_sol_price().await {
            ctx.trader.set_sol_usd(price);
            crate::market_mode::push_sample(&ctx.db, now, price);
            h24 = ch;
        }
    }
    let samples = crate::market_mode::load_samples(&ctx.db);
    inp.sol_24h_pct = h24.or_else(|| crate::market_mode::change_from_samples(&samples, now, 24));
    inp.sol_7d_pct = crate::market_mode::change_from_samples(&samples, now, 168);
    // 2 to 4. the trench: launches per hour, how far coins got, median peak market cap (from the coins the book let go of)
    crate::market_mode::trench_inputs(&ctx.db, c, now, &mut inp);
    // 5. our own lanes: win rate of the real lanes over the last day
    let from = now - c.win_rate_hours as i64 * 3_600_000;
    let recent: Vec<f64> = crate::market_mode::closed_with_modes(&ctx.db).into_iter().filter(|r| r.3 >= from).map(|r| r.2).collect();
    if !recent.is_empty() {
        inp.win_trades = recent.len() as u32;
        inp.win_rate_pct = Some(recent.iter().filter(|p| **p > 0.0).count() as f64 / recent.len() as f64 * 100.0);
    }
    // 6. the daily graduation rate from our own create and migration events (needs the baseline to cover about three days)
    if crate::deployers::history_days(&ctx.db, now) >= 3.0 {
        let day = 86_400_000;
        inp.grad_recent = Some(crate::deployers::launches_and_grads(&ctx.db, now - day, now));
        inp.grad_base = Some(crate::deployers::launches_and_grads(&ctx.db, now - 7 * day, now - day));
    }
    let r = crate::market_mode::evaluate(c, &inp);
    let changed = ctx.trader.set_market_mode(&r, now);
    let reasons = r.factors.iter().filter(|f| f.points != 0.0).map(|f| f.text.clone()).collect::<Vec<_>>().join("; ");
    ctx.hub.log(format!("market mode: {} ({:+.0} points){}", r.mode.name(), r.points, if reasons.is_empty() { String::new() } else { format!(": {reasons}") }));
    if changed {
        // logged in the journal and in the Obsidian Days note, and counted for the learning loop
        crate::market_mode::mode_log_put(&ctx.db, now, &r);
        let text = format!("Market mode is now {} ({:+.0} points). {}", r.mode.name(), r.points, if reasons.is_empty() { "No factor moved it.".to_string() } else { reasons.clone() });
        ctx.trader.learner.add_note(now, "market-mode", &text, "", "");
        ctx.hub.emit(EngineEvent::Activity { ts: now, agent: AgentId::TokenPicker, text: text.clone(), mint: None, source_url: None });
        crate::vault::on_market_mode(&ctx.db, now);
    }
    // the learning loop's per-mode numbers: every lane against the mode it was entered in (replaces the earlier lines)
    let rows: Vec<(String, String, f64)> = crate::market_mode::closed_with_modes(&ctx.db).into_iter().map(|r| (r.0, r.1, r.2)).collect();
    let lines = crate::market_mode::mode_lines(&crate::market_mode::by_mode(&rows));
    if !lines.is_empty() {
        // one journal line, updated in place (so it does not push newer notes down the list)
        let text = format!("Lanes per market mode: {}", lines.join("; "));
        ctx.db.with_conn(|cx| {
            let n = cx.execute("UPDATE learning_notes SET ts=?, text=? WHERE kind='market-mode-lanes'", rusqlite::params![now, text]).unwrap_or(0);
            if n == 0 {
                let _ = cx.execute("INSERT INTO learning_notes(ts,kind,text,source_url,mint) VALUES(?,?,?,?,?)", rusqlite::params![now, "market-mode-lanes", text, "", ""]);
            }
        });
    }
    ctx.hub.emit(EngineEvent::Market(Box::new(market_view(ctx, now))));
}

/// Run the strategy lanes once on one coin of the lifecycle book. Returns false when the coin has left the book.
async fn life_tick(ctx: &Arc<Ctx>, mint: &str, now: i64) -> bool {
    let mut c = {
        let mut g = ctx.life.lock().unwrap();
        let Some(c) = g.remove(mint) else { return false };
        ctx.life_inflight.lock().unwrap().insert(mint.to_string(), None);
        c
    };
    let keep = life_eval(ctx, &mut c, now).await;
    let parked = ctx.life_inflight.lock().unwrap().remove(mint).flatten();
    merge_parked_verdict(&mut c, parked);
    if keep {
        ctx.life.lock().unwrap().insert(mint.to_string(), c);
    } else {
        // lanes still undecided when the coin leaves the book get their one closing row
        for style in ctx.cfg.strategies.styles() {
            if !c.done.contains(&style) && ctx.trader.lane_enabled(&style) && ctx.trader.lane_pause_note(&style).is_none() && !matches!(c.shield, ShieldVerdict::Blocked(_) | ShieldVerdict::Soft(..) | ShieldVerdict::SoftA(_)) {
                lane_decision(ctx, &c.t, &style, "block", "LANE_WINDOW", &format!("Not entered: the watch ended. Closest: {}", c.closest.get(&style).cloned().unwrap_or_else(|| "nothing recorded".into())));
            }
        }
        ctx.trader.release_feed(&c.t.mint);
    }
    keep
}

/// Scam Shield for a coin the chain stage never judged (a backlog): run the cheap and chain stages now, once, and cache the verdict.
async fn lazy_shield(ctx: &Ctx, t: &FeedMsg) -> ShieldVerdict {
    let a = decide(ctx.shield.stage_a(t));
    record(ctx, t, "cheap-prefilter", &a);
    if let Some(b) = &a.block {
        return ShieldVerdict::Blocked(b.code.clone());
    }
    let Ok(Ok(_p)) = tokio::time::timeout(Duration::from_secs(8), ctx.chain_slots.acquire()).await else { return ShieldVerdict::Unchecked };
    let (res, mut facts) = ctx.shield.stage_b(t).await;
    let d = decide(res);
    record(ctx, t, "chain", &d);
    if chain_needs_retry(&d.results) {
        return ShieldVerdict::Unchecked; // the node could not be asked: undecided, tried again later (never an entry before then)
    }
    if let Some(b) = &d.block {
        return ShieldVerdict::Blocked(b.code.clone());
    }
    facts.rug = Some(ctx.shield.start_rugcheck(&t.mint));
    ShieldVerdict::Passed(Box::new(facts))
}

async fn life_eval(ctx: &Arc<Ctx>, c: &mut LifeCoin, now: i64) -> bool {
    let main_keep = life_eval_main(ctx, c, now).await;
    // learning mode: the paper explorer judges the coin once, at its own random moment, on the hard safety checks only
    let ex_keep = explorer_eval(ctx, c, now).await;
    main_keep || ex_keep
}

async fn life_eval_main(ctx: &Arc<Ctx>, c: &mut LifeCoin, now: i64) -> bool {
    let st = &ctx.cfg.strategies;
    let styles = st.styles();
    if ctx.trader.is_killed() || ctx.trader.is_updating() || now >= c.until {
        return false;
    }
    if matches!(c.shield, ShieldVerdict::Blocked(_) | ShieldVerdict::Soft(..) | ShieldVerdict::SoftA(_)) {
        // blocked once: no lane may ever enter (only the paper explorer may take a coin that soft rules blocked). The coin's state stays
        // in the trade store for the recorder and the counts.
        return false;
    }
    if ctx.mon.no_buys() {
        return true; // the feed is down: nothing can be judged, and the lanes never enter blind
    }
    let life = ctx.trader.feed.store.life_light(&c.t.mint, now);
    if life.as_ref().map(|l| l.graduated).unwrap_or(false) {
        return false;
    }
    let version = life.as_ref().map(|l| l.version).unwrap_or(0);
    let special = styles.iter().any(|s| crate::strategies::is_special_time(s, st, c.t0, c.t0 + (now - c.t0).div_euclid(1000) * 1000));
    let idle_check = (now - c.t0) % 15_000 < 1000; // the silence rule needs a look now and then even without trades
    if version == c.seen_version && !special && !idle_check {
        return true;
    }
    c.seen_version = version;
    let t = c.t.clone();
    let t0 = c.t0;
    let trades = ctx.trader.feed.store.snapshot(&t.mint);
    let launch_price = if t.v_tokens_in_bonding_curve > 0.0 { t.v_sol_in_bonding_curve / t.v_tokens_in_bonding_curve } else { 0.0 };
    let bad = creator_reputation(ctx, &t.trader_public_key);
    let facts0 = match &c.shield {
        ShieldVerdict::Passed(f) => Some((**f).clone()),
        _ => None,
    };
    if !c.desc_set {
        if let Some(f) = &facts0 {
            c.desc_set = true;
            ctx.trader.metas.set_description(&t.mint, &f.links.description);
        }
    }
    let launch_trades = facts0.as_ref().map(|f| f.launch_trades.clone()).unwrap_or_default();
    let create_slot = facts0.as_ref().and_then(|f| f.create_slot);
    let has_telegram = facts0.as_ref().map(|f| !f.links.telegram.is_empty()).unwrap_or(false);
    // launch metadata and creator reputation: measured once, when the coin's links are known (or the coin is old enough that they never will be)
    if c.boost.is_none() && (facts0.is_some() || now - c.t0 > 60_000) {
        let links = facts0.as_ref().map(|f| f.links.clone()).unwrap_or_default();
        c.boost = Some(launch_and_creator(ctx, &t, &links, now));
    }
    // a followed X account named this coin (SPEC 4e-2): its points relieve every lane's buyer bar like the launch boost does (bounded, logged)
    let thesis = ctx.thesis.for_mint(&t.mint, ctx.cfg.x_monitor.follow.boost_max);
    let boost_pts = c.boost.as_ref().map(|b| b.points()).unwrap_or(0.0) + thesis.as_ref().map(|k| k.points).unwrap_or(0.0);
    // X community score and the running bar for the attention lanes (unknown stays None and never passes)
    let (mut x_score, mut x_bar) = (None, None);
    let (mut x_community, mut ca_confirmed) = (None, None);
    if styles.iter().any(|s| (*s == st.attention_early.style || *s == st.attention_early_clean.style || *s == st.setuh_dip.style) && ctx.trader.lane_enabled(s)) {
        let xe = ctx.xmon.evaluate(&t.mint, now);
        if xe.status == crate::xmon::score::XStatus::Ready {
            // Setuh's "community coin": the coin links an X community and the X Monitor ties the bio or recent posts to the coin
            x_community = Some(xe.kind == "community");
            ca_confirmed = Some(!xe.flags.iter().any(|f| f.contains("do not mention the coin")));
            x_score = Some(xe.score);
            let mut g = ctx.x_scores.lock().unwrap();
            let v: Vec<f64> = g.iter().copied().collect();
            x_bar = crate::setups::x_bar(&v, st.x_bar.min_samples as usize, st.x_bar.sd_mult);
            if !c.x_recorded {
                c.x_recorded = true;
                g.push_back(xe.score);
                while g.len() > st.x_bar.window as usize {
                    g.pop_front();
                }
            }
        }
    }
    let top_holder_pct = facts0.as_ref().and_then(|f| {
        if f.holders.is_empty() {
            return None;
        }
        Some(f.holders.iter().filter(|h| !f.excluded.contains(&h.owner)).map(|h| h.pct).fold(0.0, f64::max))
    });
    let insiders_pct = facts0.as_ref().and_then(|f| if f.holders.is_empty() { None } else { Some(f.holders.iter().filter(|h| h.insider).map(|h| h.pct).sum::<f64>()) });
    let info = crate::strategies::CoinInfo { t0, creator: &t.trader_public_key, launch_price, launch_trades: &launch_trades, create_slot, has_telegram, creator_bad: bad.as_deref(), creator_initial_tokens: t.initial_buy, x_score, x_bar, top_holder_pct, x_community, ca_confirmed, insiders_pct, sol_usd: ctx.trader.sol_usd(), fee_pct: ctx.cfg.fees.model_pump_fun_pct_per_side, meta: ctx.trader.metas.ctx_for(&t.mint), boost_pts, thesis: thesis.clone() };
    let mut veto: Option<Result<f64, String>> = None; // computed once a tick, only when a lane wants in
    for style in &styles {
        if c.done.contains(style) || !ctx.trader.lane_enabled(style) || ctx.trader.lane_pause_note(style).is_some() || ctx.trader.mode_pauses(style) {
            continue;
        }
        if c.veto_retry.get(style).map(|(at, _)| now < *at).unwrap_or(false) {
            continue; // vetoed a moment ago for a passing reason: wait for the retry time
        }
        let lst = ctx.trader.lane_strategies(style); // the lane's own settings, learned changes included
        if let Some(why) = crate::strategies::watch_over(style, &lst, &trades, t0, now) {
            c.done.insert(style.clone());
            if st.is_control(style) {
                continue; // the control turns most coins away by design: no near miss and no decision row for each
            }
            note_near_miss(ctx, style, &t, &trades, &info, now);
            lane_decision(ctx, &t, style, "block", "LANE_WINDOW", &format!("Not entered: {}. Closest: {}", why, c.closest.get(style).cloned().unwrap_or_else(|| "nothing recorded".into())));
            continue;
        }
        if ctx.trader.lane_open(style) >= ctx.trader.max_open_now(style) {
            continue;
        }
        match crate::strategies::verdict_for(style, &lst, &trades, &info, now) {
            crate::strategies::Verdict::Wait(w) => {
                c.closest.insert(style.clone(), w);
            }
            crate::strategies::Verdict::Reject(r) => {
                c.done.insert(style.clone());
                if st.is_control(style) {
                    continue;
                }
                note_near_miss(ctx, style, &t, &trades, &info, now);
                lane_decision(ctx, &t, style, "block", "LANE_RULE", &format!("Not entered: {r}"));
            }
            crate::strategies::Verdict::Enter(detail) => {
                if veto.is_none() {
                    // Scam Shield runs once per coin before ANY lane enters: the cached verdict, or a lazy check now
                    if matches!(c.shield, ShieldVerdict::Unchecked) && now >= c.chain_next_ms {
                        c.shield = ShieldVerdict::Pending;
                        c.shield = lazy_shield(ctx, &t).await;
                        if matches!(c.shield, ShieldVerdict::Unchecked) {
                            // the node could not be asked: a few more tries a little later, then the coin is called undecided for good
                            c.chain_tries += 1;
                            c.chain_next_ms = now + 15_000;
                            if c.chain_tries >= CHAIN_TRIES {
                                c.shield = ShieldVerdict::Blocked("UNDECIDED_NODE".into());
                            }
                        }
                    }
                    veto = Some(match &mut c.shield {
                        ShieldVerdict::Passed(f) => shared_veto(ctx, &t, &trades, f).await,
                        ShieldVerdict::Blocked(code) | ShieldVerdict::Soft(code, _) | ShieldVerdict::SoftA(code) => Err(format!("Scam Shield: {code}")),
                        ShieldVerdict::Pending => Err("Scam Shield has not finished its checks yet".into()),
                        ShieldVerdict::Unchecked => Err("Scam Shield could not check the coin (too busy)".into()),
                    });
                }
                let v = veto.clone().unwrap();
                if matches!(c.shield, ShieldVerdict::Pending | ShieldVerdict::Unchecked) {
                    // not judged yet: no entry now, the lane may try again on a later trade
                    c.closest.insert(style.clone(), "waiting for Scam Shield".into());
                    continue;
                }
                match v {
                    Err(why) => {
                        let tries = c.veto_retry.get(style).map(|(_, n)| *n).unwrap_or(0);
                        if let Some(at) = veto_retry_at(&why, tries, now, c.until) {
                            // a passing cause (a thin minute, a signal, a failed lookup): try again later instead of losing the coin for good
                            c.veto_retry.insert(style.clone(), (at, tries + 1));
                            c.closest.insert(style.clone(), format!("held back ({why}), trying again"));
                        } else {
                            c.done.insert(style.clone());
                            lane_decision(ctx, &t, style, "block", "LANE_VETO", &format!("The rules said enter ({detail}) but {why}"));
                        }
                    }
                    Ok(size_factor) => {
                        c.done.insert(style.clone());
                        let age_secs = (now - t0) as f64 / 1000.0;
                        let obs = picker::observe(&trades, &t.trader_public_key, t.initial_buy, launch_price, 0.0, age_secs, now);
                        let xe = ctx.xmon.evaluate(&t.mint, now);
                        let mut features = EntryFeatures { score: 0.0, buyers: obs.unique_buyers, buys: obs.buys, sells: obs.sells, ratio: obs.ratio, curve_sol: obs.curve_sol, age_seconds: age_secs, mcap_sol: obs.mcap_sol, picked_ms: now, source_url: ctx.source_for(&t.mint).unwrap_or_default(), x_community: Some(crate::xmon::XLog::from(&xe)), ..Default::default() };
                        if let Some(m) = &c.boost {
                            launch_features(m, &mut features);
                        }
                        thesis_features(thesis.as_ref(), &mut features, now);
                        features.extra = light_extras(life.as_ref(), launch_price, now - t0);
                        let pick = Pick { mint: t.mint.clone(), symbol: t.symbol.clone(), creator: t.trader_public_key.clone(), curve_key: t.bonding_curve_key.clone(), score: 0.0, features, size_factor };
                        lane_decision(ctx, &t, style, "pass", "", &format!("Entry: {detail}"));
                        ctx.hub.log(format!("TRADE[{style}] {} {detail}", t.symbol));
                        pulse(ctx, AgentId::TokenPicker, AgentId::Executor, format!("{} pick {} handed to Executor", crate::lab::lane_label(style), t.symbol), &t.mint);
                        if let Some(Ok(sp)) = crate::setups::setup_for(style, &lst, &trades, &info, now) {
                            if let Some(pl) = sp.plan {
                                ctx.trader.set_plan(style, &t.mint, pl);
                            }
                        }
                        if lst.is_meta_lane(style) {
                            if let Some(m) = &info.meta {
                                // the exit rule "the runner dropped 40% from its peak" needs to know whose runner it was
                                ctx.db.kv_set(&format!("meta-runner:{style}:{}", t.mint), &m.runner_mint);
                            }
                        }
                        let entered = ctx.trader.try_enter(style, &pick).await;
                        if let (Ok(pid), Some(th)) = (&entered, &thesis) {
                            if *style == st.x_thesis.style {
                                // the paper trade is linked to the post that caused it (the journal, the Obsidian note and the card show it)
                                ctx.xmon.follow.set_trade(th.signal_id, *pid);
                            }
                        }
                    }
                }
            }
        }
    }
    // learning tests of an entry gate: the lane's test lane judges the coin with the tested settings (paper only, same checks)
    for style in &styles {
        let sh = learning::shadow_of(style);
        if c.done.contains(&sh) || ctx.trader.lane_test(style) != Some(false) || !ctx.trader.lane_enabled(style) || ctx.trader.lane_pause_note(style).is_some() || ctx.trader.lane_open(&sh) >= st.max_open_for(style) {
            continue;
        }
        let sst = ctx.trader.lane_strategies(&sh);
        if crate::strategies::watch_over(style, &sst, &trades, t0, now).is_some() {
            c.done.insert(sh);
            continue;
        }
        match crate::strategies::verdict_for(style, &sst, &trades, &info, now) {
            crate::strategies::Verdict::Wait(_) => {}
            crate::strategies::Verdict::Reject(_) => {
                c.done.insert(sh);
            }
            crate::strategies::Verdict::Enter(_) => {
                // only a coin Scam Shield already passed; the shared checks are the lane's own
                let ShieldVerdict::Passed(f) = &mut c.shield else { continue };
                let v = match &veto {
                    Some(v) => v.clone(),
                    None => shared_veto(ctx, &t, &trades, f).await,
                };
                veto = Some(v.clone());
                c.done.insert(sh.clone());
                if let Ok(size_factor) = v {
                    let age_secs = (now - t0) as f64 / 1000.0;
                    let obs = picker::observe(&trades, &t.trader_public_key, t.initial_buy, launch_price, 0.0, age_secs, now);
                    let mut features = EntryFeatures { score: 0.0, buyers: obs.unique_buyers, buys: obs.buys, sells: obs.sells, ratio: obs.ratio, curve_sol: obs.curve_sol, age_seconds: age_secs, mcap_sol: obs.mcap_sol, picked_ms: now, source_url: ctx.source_for(&t.mint).unwrap_or_default(), x_community: None, ..Default::default() };
                    if let Some(m) = &c.boost {
                        launch_features(m, &mut features);
                    }
                    thesis_features(thesis.as_ref(), &mut features, now);
                    features.extra = light_extras(life.as_ref(), launch_price, now - t0);
                    let pick = Pick { mint: t.mint.clone(), symbol: t.symbol.clone(), creator: t.trader_public_key.clone(), curve_key: t.bonding_curve_key.clone(), score: 0.0, features, size_factor };
                    if let Some(Ok(sp)) = crate::setups::setup_for(style, &sst, &trades, &info, now) {
                        if let Some(pl) = sp.plan {
                            ctx.trader.set_plan(&sh, &t.mint, pl);
                        }
                    }
                    if sst.is_meta_lane(style) {
                        if let Some(m) = &info.meta {
                            ctx.db.kv_set(&format!("meta-runner:{sh}:{}", t.mint), &m.runner_mint);
                        }
                    }
                    let _ = ctx.trader.try_enter(&sh, &pick).await;
                }
            }
        }
    }
    let testing = styles.iter().any(|s| ctx.trader.lane_test(s) == Some(false) && !c.done.contains(&learning::shadow_of(s)));
    testing || !styles.iter().filter(|s| ctx.trader.lane_enabled(s) && ctx.trader.lane_pause_note(s).is_none()).all(|s| c.done.contains(s))
}


// ------------------------------------------------------------------ learning mode: the paper explorer

/// The explorer's one decision for a coin (paper only). At its random moment 1 to 10 minutes into the coin's life: busy enough, under the
/// hourly cap, and past the HARD safety checks only. Returns whether the coin should stay in the book (the moment has not come yet).
async fn explorer_eval(ctx: &Arc<Ctx>, c: &mut LifeCoin, now: i64) -> bool {
    let style = ctx.cfg.learning_mode.explorer.style.clone();
    if c.explore_done || now >= c.until || !ctx.trader.lane_enabled(&style) || ctx.trader.lane_pause_note(&style).is_some() || ctx.trader.is_killed() || ctx.trader.is_updating() {
        return false;
    }
    if matches!(c.shield, ShieldVerdict::Blocked(_)) {
        return false;
    }
    let age = now - c.t0;
    if age < c.explore_at || ctx.mon.no_buys() {
        return true;
    }
    let cur = ctx.trader.learner.cur.clone();
    let lm = cur.cfg().explorer;
    let Some(ls) = ctx.trader.feed.store.life_light(&c.t.mint, now) else {
        c.explore_done = true;
        return false;
    };
    if ls.graduated {
        c.explore_done = true;
        return false;
    }
    if matches!(c.shield, ShieldVerdict::Pending) {
        return true; // Scam Shield's chain stage is still running: look again next second
    }
    c.explore_done = true;
    // busy enough: at least `minTradesPerMin` trades a minute on average since the launch (a quiet coin leaves no row: they are most coins)
    let per_min = ls.trades as f64 / (age as f64 / 60_000.0).max(1.0 / 6.0);
    if per_min < lm.min_trades_per_min {
        return false;
    }
    let t = c.t.clone();
    // the hourly cap and the open-position limit (the explorer's own: nothing else stops it in paper mode)
    if !(if ctx.trader.paper_unlimited() { cur.active() } else { cur.explorer_room(now) }) {
        lane_decision(ctx, &t, &style, "block", "EXPLORER_CAP", &format!("The hourly cap of {} learning trades is reached.", lm.cap_per_hour));
        return false;
    }
    if ctx.trader.lane_open(&style) >= ctx.trader.max_open_now(&style) {
        lane_decision(ctx, &t, &style, "block", "EXPLORER_MAX_OPEN", "The explorer's open positions are at their limit.");
        return false;
    }
    let trades = ctx.trader.feed.store.snapshot(&t.mint);
    // the hard checks, and only those
    let (mut facts, soft_code) = match &c.shield {
        ShieldVerdict::Passed(f) => ((**f).clone(), String::new()),
        ShieldVerdict::Soft(code, f) => ((**f).clone(), code.clone()),
        ShieldVerdict::SoftA(code) => match explorer_shield(ctx, &t).await {
            Ok(f) => (f, code.clone()),
            Err(why) if why.starts_with("RETRY:") && c.explore_tries + 1 < CHAIN_TRIES => {
                // the node could not be asked: not a verdict. The explorer looks at the coin again in a few seconds.
                c.explore_tries += 1;
                c.explore_done = false;
                c.explore_at = age + 8_000;
                return true;
            }
            Err(why) => {
                lane_decision(ctx, &t, &style, "block", "EXPLORER_HARD", &format!("Hard safety check: {}", why.trim_start_matches("RETRY:")));
                return false;
            }
        },
        ShieldVerdict::Unchecked => match explorer_shield(ctx, &t).await {
            Ok(f) => (f, String::new()),
            Err(why) if why.starts_with("RETRY:") && c.explore_tries + 1 < CHAIN_TRIES => {
                // the node could not be asked: not a verdict. The explorer looks at the coin again in a few seconds.
                c.explore_tries += 1;
                c.explore_done = false;
                c.explore_at = age + 8_000;
                return true;
            }
            Err(why) => {
                lane_decision(ctx, &t, &style, "block", "EXPLORER_HARD", &format!("Hard safety check: {}", why.trim_start_matches("RETRY:")));
                return false;
            }
        },
        _ => return false,
    };
    if let Err(why) = explorer_veto(ctx, &t, &trades, &mut facts).await {
        lane_decision(ctx, &t, &style, "block", "EXPLORER_HARD", &format!("Hard safety check: {why}"));
        return false;
    }
    // the compact feature vector: scores, gate values, signals, launch metadata, curve stage, buyers, flow, X data, market mode
    let t0 = c.t0;
    let launch_price = if t.v_tokens_in_bonding_curve > 0.0 { t.v_sol_in_bonding_curve / t.v_tokens_in_bonding_curve } else { 0.0 };
    let age_secs = age as f64 / 1000.0;
    let obs = picker::observe(&trades, &t.trader_public_key, t.initial_buy, launch_price, 0.0, age_secs, now);
    let xe = ctx.xmon.evaluate(&t.mint, now);
    let mut features = EntryFeatures { score: 0.0, buyers: obs.unique_buyers, buys: obs.buys, sells: obs.sells, ratio: obs.ratio, curve_sol: obs.curve_sol, age_seconds: age_secs, mcap_sol: obs.mcap_sol, picked_ms: now, source_url: ctx.source_for(&t.mint).unwrap_or_default(), ..Default::default() };
    if xe.status == crate::xmon::score::XStatus::Ready {
        features.x_community = Some(crate::xmon::XLog::from(&xe));
    }
    if c.boost.is_none() {
        c.boost = Some(launch_and_creator(ctx, &t, &facts.links, now));
    }
    if let Some(m) = &c.boost {
        launch_features(m, &mut features);
    }
    // the explorer's holder reads are a sample (a tenth of the coins); with the daily Helius budget being saved they stop
    let sampled = cur.sample_holders(&t.mint) && ctx.trader.credit_level() == crate::credits::Level::Normal;
    let sigs = if sampled { coin_signals_at_decision(ctx, &t, &trades, &facts, t0, now).await } else { coin_signals(ctx, &t, &trades, &facts, t0, now) };
    let owners = top_owners(&facts);
    features.extra = crate::curriculum::ExtraFeatures {
        progress_pct: ls.real_sol / crate::curve::GRADUATION_REAL_SOL * 100.0,
        trades_per_min: per_min,
        net_flow_60: ls.flow60,
        net_flow_300: ls.flow300,
        price_over_launch: if launch_price > 0.0 { ls.last_price / launch_price } else { 0.0 },
        drop_from_peak_pct: if ls.peak_price > 0.0 && ls.last_price > 0.0 { ((1.0 - ls.last_price / ls.peak_price) * 100.0).max(0.0) } else { 0.0 },
        top_holder_pct: owners.first().map(|o| o.1),
        insiders_pct: if facts.holders.is_empty() { None } else { Some(facts.holders.iter().filter(|h| h.insider).map(|h| h.pct).sum()) },
        sig_blocks: sigs.iter().filter(|s| s.block).count() as u32,
        sig_warns: sigs.iter().filter(|s| s.flag).count() as u32,
        x_score: if xe.status == crate::xmon::score::XStatus::Ready { Some(xe.score) } else { None },
        buyers_life: ls.unique_buyers as u32,
        holder_sampled: sampled,
        soft_block: soft_code,
        ..Default::default()
    };
    let pick = Pick { mint: t.mint.clone(), symbol: t.symbol.clone(), creator: t.trader_public_key.clone(), curve_key: t.bonding_curve_key.clone(), score: 0.0, features, size_factor: 1.0 };
    match ctx.trader.try_enter(&style, &pick).await {
        Ok(_) => lane_decision(ctx, &t, &style, "pass", "", &format!("Learning entry at {:.0} s: {:.1} trades a minute, {} buyers", age_secs, per_min, ls.unique_buyers)),
        Err(e) => lane_decision(ctx, &t, &style, "block", "EXPLORER_ENTRY", &format!("Not entered: {e}")),
    }
    false
}

/// Scam Shield's cheap and chain stages for a coin the explorer wants that main lanes never checked: the hard results only decide.
async fn explorer_shield(ctx: &Ctx, t: &FeedMsg) -> Result<ChainFacts, String> {
    let a = ctx.shield.stage_a(t);
    if let Some(h) = a.iter().find(|r| r.blocks() && crate::curriculum::is_hard_code(&r.code)) {
        return Err(h.code.clone());
    }
    let Ok(Ok(_p)) = tokio::time::timeout(Duration::from_secs(8), ctx.chain_slots.acquire()).await else { return Err("RETRY:too many coins were being checked at once".into()) };
    let (res, mut facts) = ctx.shield.stage_b(t).await;
    if chain_needs_retry(&res) {
        return Err("RETRY:the node could not be asked".into());
    }
    if let Some(h) = res.iter().find(|r| r.blocks() && crate::curriculum::is_hard_code(&r.code)) {
        return Err(h.code.clone());
    }
    facts.rug = Some(ctx.shield.start_rugcheck(&t.mint));
    Ok(facts)
}

/// The explorer's veto: creator record, the launch group, bundle and curve type, and RugCheck danger. Holder concentration, wash share,
/// graded signals, X Monitor and the serial-launcher screen are soft and are left to the model to judge.
async fn explorer_veto(ctx: &Ctx, t: &FeedMsg, trades: &[Trade], facts: &mut ChainFacts) -> Result<(), String> {
    let lm = launch_and_creator(ctx, t, &facts.links, now_ms());
    if let Some(why) = lm.dep.block.clone() {
        return Err(format!("creator record: {why}"));
    }
    let curve = trades.iter().max_by_key(|x| (x.slot, x.recv_ms)).map(|l| crate::curve::Curve { v_sol: l.v_sol, v_tokens: l.v_tokens, real_sol: l.real_sol });
    let (_, grade) = ctx.shield.launch_grade(&t.trader_public_key, trades, facts, curve);
    if grade.blocks() && crate::curriculum::is_hard_code(&grade.code) {
        return Err(format!("launch group {}", grade.code));
    }
    for r in ctx.shield.pre_buy_lane(trades, facts) {
        if r.blocks() && crate::curriculum::is_hard_code(&r.code) {
            return Err(r.code);
        }
    }
    // RugCheck: a report that has arrived is judged, danger and rugged flags block; no answer is not a block (the on-chain checks passed)
    if let Some(mut rx) = facts.rug.clone() {
        for _ in 0..12 {
            if facts.rug_done.is_some() || !matches!(rx.borrow().outcome, crate::shield::RugOutcome::Pending) {
                break;
            }
            let _ = tokio::time::timeout(Duration::from_millis(250), rx.changed()).await;
        }
        if let Some(d) = ctx.shield.judge_report_if_ready(t, facts) {
            record(ctx, t, "rugcheck", &d);
        }
        if let Some(d) = &facts.rug_done {
            if let Some(h) = d.results.iter().find(|r| r.blocks() && crate::curriculum::is_hard_code(&r.code)) {
                return Err(format!("RugCheck {}", h.code));
            }
        }
    }
    Ok(())
}

/// A lane said no. If loosening ONE of its own entry gates (as far as the 20% limit allows) would have let the coin in, the learning
/// loop follows the coin for 15 minutes to see whether the gate cost money (a missed winner) or saved it (a dodged loser).
fn note_near_miss(ctx: &Ctx, style: &str, t: &FeedMsg, trades: &[Trade], info: &crate::strategies::CoinInfo, now: i64) {
    let gates = ctx.trader.learner.near_miss_gates(style, &|tu: &learning::Tuned| matches!(crate::strategies::verdict_for(style, &tu.cfg.strategies, trades, info, now), crate::strategies::Verdict::Enter(_)));
    let price = trades.iter().max_by_key(|x| (x.slot, x.recv_ms)).map(|x| x.price()).unwrap_or(0.0);
    ctx.trader.learner.record_near_miss(style, gates, &t.mint, &t.symbol, now, price);
}

/// Feed the followed near-miss coins the prices the trade store still holds (the recorded trades of each coin).
fn near_miss_tick(ctx: &Ctx, now: i64) {
    let store = &ctx.trader.feed.store;
    let prices = |m: &str| -> Vec<(i64, f64)> {
        let mut v: Vec<(i64, f64)> = store.snapshot(m).iter().filter(|x| x.price() > 0.0).map(|x| (x.recv_ms, x.price())).collect();
        v.sort_by_key(|x| x.0);
        v
    };
    if ctx.trader.learner.resolve_near_misses(now, &prices) > 0 {
        ctx.trader.learner.emit(now);
    }
}

/// One coin through the lifecycle book on its own clock (tests and the replay): registered with an already known Scam Shield verdict,
/// then evaluated every `tick_ms` until it leaves the book or `budget_ms` runs out. The same `life_eval` the live loop runs.
#[cfg(test)]
async fn strategy_watch_with(ctx: Arc<Ctx>, t: FeedMsg, t0: i64, facts: ChainFacts, tick_ms: u64, budget_ms: i64) {
    ctx.trader.hold_feed(&t.mint, &t.bonding_curve_key);
    ctx.life.lock().unwrap().remove(&t.mint);
    life_register(&ctx, &t, t0, ShieldVerdict::Passed(Box::new(facts)), now_ms() + budget_ms);
    life_run_one(&ctx, &t.mint, tick_ms).await;
}

#[cfg(test)]
async fn life_run_one(ctx: &Arc<Ctx>, mint: &str, tick_ms: u64) {
    loop {
        tokio::time::sleep(Duration::from_millis(tick_ms)).await;
        if !life_tick(ctx, mint, now_ms()).await {
            break;
        }
    }
}

fn lane_decision(ctx: &Ctx, t: &FeedMsg, style: &str, outcome: &str, reason: &str, detail: &str) {
    ctx.db.insert_decision(&DecisionRow { ts: now_ms(), mint: t.mint.clone(), symbol: t.symbol.clone(), stage: format!("lane:{style}"), outcome: outcome.into(), reason: reason.into(), detail: detail.into(), verdict: String::new() });
}

/// The graded signals (SPEC 7d) for one coin from what we already hold: trades, holders, the curve. The holder balance and funding
/// checks stay "not measured" here: they cost node calls and run only at a lane's decision point (`coin_signals_at_decision`).
fn coin_signals(ctx: &Ctx, t: &FeedMsg, trades: &[Trade], facts: &ChainFacts, t0: i64, now: i64) -> Vec<crate::signals::Signal> {
    coin_signals_with(ctx, t, trades, facts, t0, now, &crate::holder_checks::HolderExtras::default())
}

/// Top holders that are not the curve or a pool, biggest first: (owner, percent of the supply).
fn top_owners(facts: &ChainFacts) -> Vec<(String, f64)> {
    let mut v: Vec<(String, f64)> = facts.holders.iter().filter(|h| !facts.excluded.contains(&h.owner)).map(|h| (h.owner.clone(), h.pct)).collect();
    v.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    v
}

fn coin_signals_with(ctx: &Ctx, t: &FeedMsg, trades: &[Trade], facts: &ChainFacts, t0: i64, now: i64, extras: &crate::holder_checks::HolderExtras) -> Vec<crate::signals::Signal> {
    let cfg = &ctx.cfg.filters.signals;
    if !cfg.enabled {
        return vec![];
    }
    let last = trades.iter().max_by_key(|x| (x.slot, x.recv_ms));
    let launch_price = if t.v_tokens_in_bonding_curve > 0.0 { t.v_sol_in_bonding_curve / t.v_tokens_in_bonding_curve } else { 0.0 };
    let holder_pcts: Vec<f64> = top_owners(facts).into_iter().map(|h| h.1).collect();
    let clean = facts.core.iter().all(|r| !r.blocks()) && holder_pcts.first().map(|p| *p <= ctx.cfg.filters.max_single_holder_pct).unwrap_or(false);
    let input = crate::signals::SignalInput {
        trades,
        t0,
        now_ms: now,
        mcap_sol: last.map(|l| l.mcap_sol()).unwrap_or(0.0),
        progress_pct: last.map(|l| l.real_sol / crate::curve::GRADUATION_REAL_SOL * 100.0).unwrap_or(0.0),
        launch_price,
        holder_pcts,
        holder_sol: extras.sol.clone(),
        holder_tokens: extras.tokens.clone(),
        holder_funded_ms: extras.funded_ms.clone(),
        funder_and_holders_clean: clean,
        fee_pct_per_side: ctx.cfg.fees.model_pump_fun_pct_per_side,
    };
    crate::signals::evaluate(cfg, &input)
}

/// The graded signals for a coin that reached a lane's decision point. When the cheap signals do not block it already and
/// `filters.signals.holderRpcChecks` is on, the top holders' wallet balances and first-funding times are read (cached per owner, at
/// most 2 node calls at once, paused after a 429) and the two holder signals are measured. A read that fails leaves the signal
/// "not measured": it never blocks, and the gap is written to the decision log.
async fn coin_signals_at_decision(ctx: &Ctx, t: &FeedMsg, trades: &[Trade], facts: &ChainFacts, t0: i64, now: i64) -> Vec<crate::signals::Signal> {
    let base = coin_signals(ctx, t, trades, facts, t0, now);
    let cfg = &ctx.cfg.filters.signals;
    if base.is_empty() || !cfg.holder_rpc_checks || crate::signals::first_block(&base).is_some() || ctx.trader.credit_level() == crate::credits::Level::Minimum {
        return base;
    }
    let owners = top_owners(facts);
    if owners.is_empty() {
        return base;
    }
    let extras = ctx.holder_checks.measure(&owners, cfg, ctx.cfg.filters.funder.fresh_hours, ctx.cfg.filters.funder.budget_ms).await;
    let sigs = coin_signals_with(ctx, t, trades, facts, t0, now, &extras);
    if ctx.holder_checks.first_log(&t.mint) || extras.fresh {
        let blocked = crate::signals::first_block(&sigs);
        ctx.db.insert_decision(&DecisionRow { ts: now_ms(), mint: t.mint.clone(), symbol: t.symbol.clone(), stage: "signals".into(), outcome: if blocked.is_some() { "block" } else { "pass" }.into(), reason: blocked.as_ref().map(|b| b.0.clone()).unwrap_or_default(), detail: crate::signals::detail_json(&sigs), verdict: String::new() });
        if !extras.notes.is_empty() {
            let text = format!("{}: {} (unknown never blocks)", t.symbol, extras.notes.join("; "));
            ctx.db.insert_decision(&DecisionRow { ts: now_ms(), mint: t.mint.clone(), symbol: t.symbol.clone(), stage: "lane-holder-checks".into(), outcome: "pass".into(), reason: "UNKNOWN".into(), detail: text.clone(), verdict: String::new() });
            ctx.hub.log(format!("signals: holder checks incomplete, {text}"));
        }
    }
    sigs
}

/// What every strategy lane must pass before a buy, the same as the other lanes: Scam Shield's graded launch-slot check, pre-buy rules,
/// the RugCheck verdict (or the half-size on-chain fallback), and X Monitor. Ok(size factor) or Err(plain reason).
async fn shared_veto(ctx: &Ctx, t: &FeedMsg, trades: &[Trade], facts: &mut ChainFacts) -> Result<f64, String> {
    // the creator's record and the serial-launch screen (SPEC 6g), on the creator as it is now
    let lm = launch_and_creator(ctx, t, &facts.links, now_ms());
    if let Some(why) = creator_rule_block(&lm) {
        return Err(format!("Creator rule: {why}"));
    }
    let curve = trades.iter().max_by_key(|x| (x.slot, x.recv_ms)).map(|l| crate::curve::Curve { v_sol: l.v_sol, v_tokens: l.v_tokens, real_sol: l.real_sol });
    let (_, grade) = ctx.shield.launch_grade(&t.trader_public_key, trades, facts, curve);
    if grade.blocks() {
        return Err(format!("Scam Shield pre-buy: {}", grade.code));
    }
    let d = decide(ctx.shield.pre_buy_lane(trades, facts).into_iter().collect());
    if let Some(b) = &d.block {
        return Err(format!("Scam Shield pre-buy: {}", b.code));
    }
    // the graded signals again, on the coin as it is now (a lane may enter minutes after the watch ended)
    let t0 = trades.iter().map(|x| x.recv_ms).min().unwrap_or_else(now_ms);
    let sigs = coin_signals_at_decision(ctx, t, trades, facts, t0, now_ms()).await;
    if let Some((code, text)) = crate::signals::first_block(&sigs) {
        return Err(format!("Scam Shield signal {code}: {text}"));
    }
    let (gate, recs) = ctx.shield.rug_gate(t, facts).await;
    for (stage, dd) in &recs {
        record(ctx, t, stage, dd);
    }
    let factor = match gate {
        RugGate::Full => 1.0,
        RugGate::Half => FALLBACK_SIZE_FACTOR,
        RugGate::Block(code) => return Err(format!("Scam Shield: RugCheck / on-chain check ({code})")),
    };
    let xe = ctx.xmon.evaluate(&t.mint, now_ms());
    if xe.is_blocked() {
        return Err(format!("X Monitor block: {}", xe.blocks.first().cloned().unwrap_or_default()));
    }
    Ok(factor)
}

/// Five minutes after a high-scoring coin was skipped: what did its price do? Recorded as an efficiency note.
async fn missed_watch(ctx: Arc<Ctx>, mint: String, symbol: String, score: f64, blocked_by: String, base_price: f64, from_ms: i64) {
    tokio::time::sleep(Duration::from_millis(MISSED_WINDOW_MS as u64 + 1500)).await;
    let trades = ctx.trader.feed.store.snapshot(&mint);
    let out = learning::missed_outcome(&trades, base_price, from_ms);
    let text = learning::missed_text(&symbol, score, &blocked_by, out);
    let src = ctx.source_for(&mint).unwrap_or_default();
    ctx.trader.learner.add_note(now_ms(), "missed", &text, &src, &mint);
    crate::vault::missed_coin(&ctx.db, now_ms(), score, &text, &mint);
    ctx.hub.log(format!("LEARNING {text}"));
    ctx.trader.learner.emit(now_ms());
    ctx.trader.release_feed(&mint);
}

/// Scripted market: injects the scenario's trades into the trade store at their offsets, then runs the normal
/// observation -> score -> entry path. After a restart (the coin already has a position) it only continues the
/// market, so the resumed position meets the same prices it would have met live.
async fn replay_drive(ctx: Arc<Ctx>, sc: crate::replay::Scenario) {
    let key = format!("replay_t0:{}", sc.name);
    let restart = ctx.db.mint_has_position(&sc.create.mint);
    let t0 = match (restart, ctx.db.kv_get(&key).and_then(|v| v.parse::<i64>().ok())) {
        (true, Some(t)) => t,
        _ => {
            let t = now_ms();
            ctx.db.kv_set(&key, &t.to_string());
            t
        }
    };
    let t = sc.create.clone();
    ctx.trader.hold_feed(&t.mint, &t.bonding_curve_key);
    ctx.hub.emit(EngineEvent::Token { ts: t0, mint: t.mint.clone(), symbol: t.symbol.clone(), name: t.name.clone(), creator: t.trader_public_key.clone(), mcap_sol: t.market_cap_sol });
    let store = ctx.trader.feed.store.clone();
    let mint = t.mint.clone();
    let events = sc.events;
    tokio::spawn(async move {
        for (off, tr) in events {
            let due = t0 + off;
            let now = now_ms();
            if due > now {
                tokio::time::sleep(Duration::from_millis((due - now) as u64)).await;
            }
            store.add(Trade { recv_ms: due, mint: mint.clone(), ..tr });
        }
    });
    if restart {
        ctx.hub.log(format!("REPLAY: restart detected, the scripted market continues from its original clock (started {} s ago)", (now_ms() - t0) / 1000));
        return;
    }
    ctx.db.upsert_token(&t.mint, t0, &t.name, &t.symbol, &t.trader_public_key, t.market_cap_sol);
    observe_and_trade(ctx.clone(), t, t0, ChainFacts::default()).await;
}

fn pick_clone(p: &Pick) -> Pick {
    Pick { mint: p.mint.clone(), symbol: p.symbol.clone(), creator: p.creator.clone(), curve_key: p.curve_key.clone(), score: p.score, features: p.features.clone(), size_factor: p.size_factor }
}

/// Paper variant `dip-40pct`: after the observation gate, wait (until the coin is 4 minutes old) for a 40-50% dip
/// from the peak with buy volume expanding, then enter. Holds the trade feed for the coin while it watches.
async fn dip_watch(ctx: Arc<Ctx>, p: Pick, t0: i64) {
    let until = t0 + 240_000;
    let style = ctx.cfg.entry.paper_variant.style.clone();
    loop {
        tokio::time::sleep(Duration::from_secs(1)).await;
        let now = now_ms();
        if now >= until || ctx.mon.no_buys() {
            break;
        }
        let trades = ctx.trader.feed.store.snapshot(&p.mint);
        if trades.iter().any(|x| !x.is_buy && x.user == p.creator) {
            break; // creator sold: not a dip we buy
        }
        if let Some(dip) = picker::dip_signal(&trades, now, &ctx.cfg) {
            ctx.hub.log(format!("TRADE[{style}] dip signal on {}: {dip:.1}% below the peak with buying expanding", p.symbol));
            pulse(&ctx, AgentId::TokenPicker, AgentId::Executor, format!("Dip pick {} ({dip:.0}% off the peak) handed to Executor", p.symbol), &p.mint);
            let _ = ctx.trader.try_enter(&style, &p).await;
            break;
        }
    }
    ctx.trader.release_feed(&p.mint);
}

#[cfg(test)]
mod it_default_flow;

#[cfg(test)]
mod tests {
    use super::*;

    // ---------------------------------------------------------------- RugCheck outage, end to end through observe_and_trade

    use crate::shield::rules::Holder;

    fn test_ctx(answers: Vec<Result<Option<serde_json::Value>, String>>, require_rugcheck: bool) -> Arc<Ctx> {
        test_ctx_signals(answers, require_rugcheck, false)
    }

    /// `signals_on`: the graded signals (SPEC 7d) are switched on; the scripted markets of the older tests are one-way launches, so they run with them off.
    fn test_ctx_signals(answers: Vec<Result<Option<serde_json::Value>, String>>, require_rugcheck: bool, signals_on: bool) -> Arc<Ctx> {
        test_ctx_holders(answers, require_rugcheck, signals_on, None)
    }

    /// `fake`: a scripted node for the holder balance and funding reads (the default is a dead local port).
    fn test_ctx_holders(answers: Vec<Result<Option<serde_json::Value>, String>>, require_rugcheck: bool, signals_on: bool, fake: Option<Arc<dyn crate::holder_checks::HolderRpc>>) -> Arc<Ctx> {
        let mut cfg = Config::from_json(include_str!("../../config.json")).unwrap();
        cfg.paper.max_learning = false; // the older tests check the normal limits; the take-every-trade mode has its own tests
        cfg.filters.signals.enabled = signals_on;
        cfg.filters.require_rugcheck = require_rugcheck;
        cfg.paper_fill.buy_fail_pct = 0.0;
        cfg.paper_fill.sell_fail_pct = 0.0;
        cfg.paper_fill.delay_ms_min = 0;
        cfg.paper_fill.delay_ms_max = 0;
        let db = Arc::new(Db::open(":memory:").unwrap());
        let hub = Hub::new();
        let rpc = Arc::new(Rpc::new("http://127.0.0.1:9", 50.0));
        let dir = std::env::temp_dir().join(format!("ct-eng-{}-{}", now_ms(), answers.len()));
        let trader = Trader::new(cfg.clone(), db.clone(), hub.clone(), TradeFeed::offline(), None, 150.0, dir, true);
        let rc = Arc::new(crate::shield::net::RugCheck::scripted(answers, vec![Duration::from_millis(5); 3]));
        let holder_checks = match fake {
            Some(f) => crate::holder_checks::HolderChecks::new(f, db.clone()),
            None => crate::holder_checks::HolderChecks::new(rpc.clone(), db.clone()),
        };
        let shield = Shield::with_rugcheck(cfg.clone(), db.clone(), rpc, ShieldOpts { relax_egress: false }, rc);
        Arc::new(Ctx { cfg: cfg.clone(), links: Default::default(), shield, holder_checks, xmon: crate::xmon::XMon::new(db.clone(), hub.clone(), cfg.x_monitor.clone()), trader, hub, db, mon: Arc::new(MonitorState::default()), chain_slots: Semaphore::new(6), checking: AtomicU32::new(0), observing: AtomicU32::new(0), picked: AtomicU32::new(0), inflight_tokens: AtomicU32::new(0), dropped_tokens: AtomicU32::new(0), dropped_watch: AtomicU32::new(0), life: Default::default(), life_inflight: Default::default(), x_scores: Default::default(), thesis: Default::default() })
    }

    fn create() -> FeedMsg {
        match crate::pump::parse_feed(crate::pump::tests::REAL_CREATE) {
            crate::pump::Parsed::Create(m) => m,
            _ => panic!(),
        }
    }

    /// A busy coin: 16 different buyers over the last 55 s, the curve filling up to 15.5 SOL. It scores far above 80
    /// and passes every entry and pre-buy rule, so only the RugCheck step decides whether it is bought and at what size.
    fn seed_busy_coin(ctx: &Ctx, t: &FeedMsg) {
        ctx.trader.hold_feed(&t.mint, &t.bonding_curve_key);
        let now = now_ms();
        for i in 0..16u64 {
            let age_s = if i < 3 { 50 - i as i64 * 8 } else { 27 - (i as i64 - 3) * 2 };
            ctx.trader.feed.store.add(Trade {
                mint: t.mint.clone(),
                user: format!("buyer{i:02}xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx"),
                is_buy: true,
                sol: 1.0,
                tokens: 20_000_000.0,
                slot: 300_000_000 + i * 40,
                signature: format!("sig{i}"),
                recv_ms: now - age_s * 1000,
                v_sol: 30.0 + (i as f64 + 1.0) * 1.0,
                v_tokens: 7.0e8,
                real_sol: (i as f64 + 1.0) * 1.0,
                ..Default::default()
            });
        }
    }

    fn clean_facts(ctx: &Ctx, t: &FeedMsg) -> ChainFacts {
        let mut f = ChainFacts::default();
        f.excluded.insert(t.bonding_curve_key.clone());
        f.mint_info = Some(crate::shield::rules::MintInfo { program: "spl-token-2022".into(), supply: 1.0e15, decimals: 6, ..Default::default() });
        f.core = vec![crate::shield::rules::CheckResult::pass("dev_snipe", "x"), crate::shield::rules::CheckResult::pass("bundle", "x")];
        f.rug = Some(ctx.shield.start_rugcheck(&t.mint));
        f
    }

    fn opened_size(ctx: &Ctx) -> Option<f64> {
        ctx.db.with_conn(|c| c.query_row("SELECT size_sol FROM positions ORDER BY id LIMIT 1", [], |r| r.get::<_, f64>(0)).ok())
    }

    fn five_502() -> Vec<Result<Option<serde_json::Value>, String>> {
        (0..4).map(|_| Err("rugcheck http 502".to_string())).collect()
    }

    #[tokio::test]
    async fn rugcheck_down_but_onchain_checks_pass_buys_at_half_size() {
        let ctx = test_ctx(five_502(), false);
        *ctx.shield.holders_stub.lock().unwrap() = Some(Ok(vec![Holder { owner: create().bonding_curve_key, pct: 60.0, insider: false }, Holder { owner: "w1".into(), pct: 3.0, insider: false }]));
        let t = create();
        seed_busy_coin(&ctx, &t);
        let normal = ctx.trader.lane("momentum").unwrap().risk.lock().unwrap().size();
        let facts = clean_facts(&ctx, &t);
        observe_and_trade(ctx.clone(), t.clone(), now_ms() - 61_000, facts).await;
        let size = opened_size(&ctx).expect("the coin was bought");
        assert!((size - normal / 2.0).abs() < 1e-9, "half of {normal}, got {size}");
        let rows: Vec<(String, String, String)> = ctx.db.with_conn(|c| c.prepare("SELECT stage, outcome, detail FROM decisions WHERE mint=?").unwrap().query_map([&t.mint], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap().flatten().collect());
        let fb = rows.iter().find(|r| r.0 == "rugcheck-fallback").expect("fallback decision recorded");
        assert_eq!(fb.1, "pass");
        assert!(fb.2.contains("RugCheck unavailable, passed on-chain checks"), "{}", fb.2);
    }

    #[tokio::test]
    async fn rugcheck_report_ok_buys_at_full_size() {
        let report = serde_json::json!({"rugged": false, "creator": "c", "token": {"supply": 1.0e15}, "topHolders": [{"owner": "w1", "pct": 2.0}], "risks": [], "fileMeta": {"image": "i"}});
        let ctx = test_ctx(vec![Ok(Some(report))], false);
        let t = create();
        seed_busy_coin(&ctx, &t);
        let normal = ctx.trader.lane("momentum").unwrap().risk.lock().unwrap().size();
        let facts = clean_facts(&ctx, &t);
        observe_and_trade(ctx.clone(), t.clone(), now_ms() - 61_000, facts).await;
        assert!((opened_size(&ctx).expect("bought") - normal).abs() < 1e-9);
    }

    fn meta_row(ctx: &Ctx, mint: &str) -> serde_json::Value {
        let d: String = ctx.db.with_conn(|c| c.query_row("SELECT detail FROM decisions WHERE mint=? AND stage='launch-meta'", [mint], |r| r.get(0)).expect("a launch-meta row"));
        serde_json::from_str(&d).unwrap()
    }

    #[tokio::test]
    async fn launch_metadata_and_the_creator_record_are_logged_and_a_serial_launcher_is_skipped() {
        let report = serde_json::json!({"rugged": false, "creator": "c", "token": {"supply": 1.0e15}, "topHolders": [{"owner": "w1", "pct": 2.0}], "risks": [], "fileMeta": {"image": "i"}});
        // control: one other launch an hour ago is fine, the coin is bought, and the metadata is logged
        let ctx = test_ctx(vec![Ok(Some(report.clone()))], false);
        let t = create();
        crate::deployers::record_create(&ctx.db, "other1", &t.trader_public_key, now_ms() - 600_000);
        seed_busy_coin(&ctx, &t);
        let mut facts = clean_facts(&ctx, &t);
        facts.links = crate::shield::rules::SocialLinks { telegram: "https://t.me/x".into(), twitter: "https://x.com/x".into(), website: "https://x.io".into(), ..Default::default() };
        observe_and_trade(ctx.clone(), t.clone(), now_ms() - 61_000, facts).await;
        assert!(opened_size(&ctx).is_some(), "one other launch does not stop it");
        let m = meta_row(&ctx, &t.mint);
        assert_eq!((m["telegram"].as_bool(), m["socials"].as_u64(), m["creatorLaunches1h"].as_u64(), m["serialSkip"].as_bool()), (Some(true), Some(3), Some(1), Some(false)));
        assert!(m["launchBoost"].as_f64().unwrap() >= 6.0, "telegram and three links: {m}");
        let id: i64 = ctx.db.with_conn(|c| c.query_row("SELECT id FROM positions LIMIT 1", [], |r| r.get(0)).unwrap());
        let f = ctx.trader.learner.features_of(id).unwrap();
        assert_eq!((f.telegram, f.socials), (true, 3));
        assert!(f.launch_boost > 0.0 && f.creator_launches_1h == 1, "{f:?}");
        // two other launches in the last hour: skipped, the count is logged, the gate says why
        let ctx2 = test_ctx(vec![Ok(Some(report))], false);
        crate::deployers::record_create(&ctx2.db, "other1", &t.trader_public_key, now_ms() - 600_000);
        crate::deployers::record_create(&ctx2.db, "other2", &t.trader_public_key, now_ms() - 1_200_000);
        seed_busy_coin(&ctx2, &t);
        let facts2 = clean_facts(&ctx2, &t);
        observe_and_trade(ctx2.clone(), t.clone(), now_ms() - 61_000, facts2).await;
        assert!(opened_size(&ctx2).is_none(), "a serial launcher is skipped");
        let m2 = meta_row(&ctx2, &t.mint);
        assert_eq!((m2["creatorLaunches1h"].as_u64(), m2["serialSkip"].as_bool()), (Some(2), Some(true)));
        let det: String = ctx2.db.with_conn(|c| c.query_row("SELECT detail FROM decisions WHERE mint=? AND stage='observation'", [&t.mint], |r| r.get(0)).unwrap());
        assert!(det.contains("Creator rule: serial launcher"), "{det}");
    }

    #[tokio::test]
    async fn a_creator_with_many_launches_and_no_bond_is_blocked_only_after_the_history_is_long_enough() {
        let report = serde_json::json!({"rugged": false, "creator": "c", "token": {"supply": 1.0e15}, "topHolders": [{"owner": "w1", "pct": 2.0}], "risks": [], "fileMeta": {"image": "i"}});
        let t = create();
        let day = 86_400_000i64;
        // 6 launches over 5 days, none bonded: blocked
        let ctx = test_ctx(vec![Ok(Some(report.clone()))], false);
        for i in 0..6 {
            crate::deployers::record_create(&ctx.db, &format!("old{i}"), &t.trader_public_key, now_ms() - 5 * day + i as i64 * 7_200_000 + 3_600_000);
        }
        seed_busy_coin(&ctx, &t);
        let f = clean_facts(&ctx, &t);
        observe_and_trade(ctx.clone(), t.clone(), now_ms() - 61_000, f).await;
        assert!(opened_size(&ctx).is_none());
        assert_eq!(meta_row(&ctx, &t.mint)["block"].as_bool(), Some(true));
        // the same record over one day only: still building, nothing is blocked
        let ctx2 = test_ctx(vec![Ok(Some(report))], false);
        for i in 0..6 {
            crate::deployers::record_create(&ctx2.db, &format!("old{i}"), &t.trader_public_key, now_ms() - day / 2 + i as i64 * 1000);
        }
        seed_busy_coin(&ctx2, &t);
        let f2 = clean_facts(&ctx2, &t);
        observe_and_trade(ctx2.clone(), t.clone(), now_ms() - 61_000, f2).await;
        assert!(opened_size(&ctx2).is_some(), "building: no block");
    }

    #[tokio::test]
    async fn the_strategy_lanes_also_skip_a_serial_launcher_and_a_blocked_creator() {
        let t = create();
        let run = |others: u32| {
            let t = t.clone();
            async move {
            let ctx = test_ctx(good_report(), false);
            for i in 0..others {
                crate::deployers::record_create(&ctx.db, &format!("o{i}"), &t.trader_public_key, now_ms() - 300_000 - i as i64 * 1000);
            }
            let t0 = seed_market(&ctx, &t, 170, |s| {
                climb_to_55(s);
                for i in 0..14 {
                    s.trade(100.0 + i as f64 * 6.0, &format!("h{i:02}"), true, 0.25);
                }
            });
            strategy_watch_with(ctx.clone(), t.clone(), t0, lane_facts(&ctx, &t), 20, 700).await;
            (lane_positions(&ctx, "grad-confirm"), lane_rows(&ctx, &t.mint, "grad-confirm"))
            }
        };
        let (n, rows) = run(1).await;
        assert_eq!(n, 1, "{rows:?}");
        let (n, rows) = run(2).await;
        assert_eq!(n, 0);
        assert!(rows[0].2.contains("Creator rule: serial launcher"), "{rows:?}");
    }

    #[tokio::test]
    async fn the_shared_boost_settings_come_from_the_main_lane_so_the_learning_loop_tunes_both() {
        let ctx = test_ctx(good_report(), false);
        let (lb, dp) = ctx.trader.boost_cfgs();
        assert_eq!((lb.max_points, dp.proven_boost_points), (8.0, 4.0));
        assert!(!ctx.cfg.post_grad_boost.enabled, "the BOOST lane ships off");
    }

    /// Give the coin an X profile that the extension has "read". With `reuse`, an earlier coin used the same account.
    fn seed_x(ctx: &Ctx, t: &FeedMsg, reuse: bool) {
        use crate::xmon::{model::*, ExtStatus};
        let now = now_ms();
        ctx.xmon.set_ext_status(ExtStatus { logged_in: Some(true), ..Default::default() }, now);
        let user = XUser { rest_id: "111".into(), screen_name: "moonbearsol".into(), name: "Moon Bear".into(), created_at_ms: now - 90 * 86_400_000, followers: 8000, following: 100, statuses: 300, ..Default::default() };
        let res = |id: u64| XResult { job_id: id, kind: "profile".into(), key: "moonbearsol".into(), ok: true, state: "ok".into(), user: Some(user.clone()), posts: vec![XTweet { id: "1".into(), text: "Moon Bear is live".into(), views: 10_000, likes: 250, author: Some(user.clone()), ..Default::default() }], ..Default::default() };
        if reuse {
            ctx.xmon.note_coin("EARLIER", "OLDCOIN", "Old Coin", "https://x.com/moonbearsol", now - 3_600_000);
        }
        ctx.xmon.note_coin(&t.mint, &t.symbol, &t.name, "https://x.com/moonbearsol", now - 61_000);
        assert!(ctx.xmon.queue_coin(&t.mint, now) > 0);
        let j = ctx.xmon.next_job(now).unwrap();
        ctx.xmon.submit(res(j.id), now).unwrap();
        if reuse {
            ctx.db.with_conn(|c| c.execute("UPDATE x_coins SET rest_id='111' WHERE mint='EARLIER'", []).unwrap());
        }
    }

    fn decisions_of(ctx: &Ctx, mint: &str, stage: &str) -> Vec<(String, String, String)> {
        ctx.db.with_conn(|c| c.prepare("SELECT outcome, reason, detail FROM decisions WHERE mint=? AND stage=?").unwrap().query_map([mint, stage], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap().flatten().collect())
    }

    #[tokio::test]
    async fn an_x_hard_block_stops_a_coin_that_would_be_bought_and_is_recorded() {
        let report = serde_json::json!({"rugged": false, "creator": "c", "token": {"supply": 1.0e15}, "topHolders": [{"owner": "w1", "pct": 2.0}], "risks": [], "fileMeta": {"image": "i"}});
        let ctx = test_ctx(vec![Ok(Some(report))], false);
        let t = create();
        seed_busy_coin(&ctx, &t);
        seed_x(&ctx, &t, true);
        let facts = clean_facts(&ctx, &t);
        observe_and_trade(ctx.clone(), t.clone(), now_ms() - 61_000, facts).await;
        assert!(opened_size(&ctx).is_none(), "a reused X account is a hard block");
        let d = decisions_of(&ctx, &t.mint, "x-monitor");
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].0, "block");
        assert_eq!(d[0].1, "X_BLOCK");
        assert!(d[0].2.contains("blocked this coin"), "{}", d[0].2);
        let obs = decisions_of(&ctx, &t.mint, "observation");
        assert!(obs[0].2.contains("X Monitor block"), "{}", obs[0].2);
        // the Scam Shield summary does not count X rows as scam blocks
        let (_, blocked, _, by) = ctx.db.summary(0);
        assert_eq!(blocked, 0);
        assert!(by.iter().all(|r| r.reason != "X_BLOCK"));
    }

    #[tokio::test]
    async fn x_unknown_changes_nothing_and_x_ready_is_saved_with_the_trade() {
        let report = || serde_json::json!({"rugged": false, "creator": "c", "token": {"supply": 1.0e15}, "topHolders": [{"owner": "w1", "pct": 2.0}], "risks": [], "fileMeta": {"image": "i"}});
        // X never connected: the coin is bought as before, and the decision says unknown
        let ctx = test_ctx(vec![Ok(Some(report()))], false);
        let t = create();
        seed_busy_coin(&ctx, &t);
        ctx.xmon.note_coin(&t.mint, &t.symbol, &t.name, "https://x.com/moonbearsol", now_ms());
        let facts = clean_facts(&ctx, &t);
        observe_and_trade(ctx.clone(), t.clone(), now_ms() - 61_000, facts).await;
        assert!(opened_size(&ctx).is_some(), "unknown is not a block");
        let d = decisions_of(&ctx, &t.mint, "x-monitor");
        assert_eq!(d[0].0, "pass");
        assert!(d[0].2.contains("unknown"), "{}", d[0].2);
        // X ready: bought, and every component is saved with the position
        let ctx2 = test_ctx(vec![Ok(Some(report()))], false);
        seed_busy_coin(&ctx2, &t);
        seed_x(&ctx2, &t, false);
        let facts = clean_facts(&ctx2, &t);
        observe_and_trade(ctx2.clone(), t.clone(), now_ms() - 61_000, facts).await;
        assert!(opened_size(&ctx2).is_some());
        let id = ctx2.db.with_conn(|c| c.query_row("SELECT id FROM positions ORDER BY id LIMIT 1", [], |r| r.get::<_, i64>(0)).unwrap());
        let f = crate::learning::features_for(&ctx2.db, id).unwrap();
        let x = f.x_community.expect("x community saved with the entry");
        assert_eq!(x.status, "ready");
        assert!(x.points > 0 && x.points <= 15);
        assert!(x.components.engagement > 0.0);
        assert_eq!(x.handle, "moonbearsol");
    }

    #[tokio::test]
    async fn rugcheck_danger_flag_stops_the_watch_early_and_nothing_is_bought() {
        let danger = serde_json::json!({"rugged": false, "creator": "c", "token": {"supply": 1.0e15}, "topHolders": [], "risks": [{"name": "Copycat token", "level": "danger", "description": "x"}]});
        let ctx = test_ctx(vec![Ok(Some(danger))], false);
        *ctx.shield.holders_stub.lock().unwrap() = Some(Ok(vec![]));
        let t = create();
        seed_busy_coin(&ctx, &t);
        let facts = clean_facts(&ctx, &t);
        // the coin is brand new (60 s of watching ahead): the danger report must end the watch within a moment
        let started = std::time::Instant::now();
        tokio::time::timeout(Duration::from_secs(5), observe_and_trade(ctx.clone(), t.clone(), now_ms(), facts)).await.expect("ended early");
        assert!(started.elapsed() < Duration::from_secs(5));
        assert!(opened_size(&ctx).is_none());
        let n: i64 = ctx.db.with_conn(|c| c.query_row("SELECT COUNT(*) FROM decisions WHERE mint=? AND stage='rugcheck' AND outcome='block' AND reason='RUGCHECK_DANGER'", [&t.mint], |r| r.get(0)).unwrap());
        assert_eq!(n, 1);
    }

    #[tokio::test]
    async fn require_rugcheck_on_buys_nothing_when_rugcheck_is_down() {
        let ctx = test_ctx(five_502(), true);
        *ctx.shield.holders_stub.lock().unwrap() = Some(Ok(vec![]));
        let t = create();
        seed_busy_coin(&ctx, &t);
        let facts = clean_facts(&ctx, &t);
        observe_and_trade(ctx.clone(), t.clone(), now_ms() - 61_000, facts).await;
        assert!(opened_size(&ctx).is_none());
        let score_rows: i64 = ctx.db.with_conn(|c| c.query_row("SELECT COUNT(*) FROM scores WHERE picked=0 AND gates LIKE '%RugCheck or on-chain%'", [], |r| r.get(0)).unwrap());
        assert_eq!(score_rows, 1, "the funnel can see which gate stopped the coin");
    }


    // ---------------------------------------------------------------- graded launch check, mayhem, Global fees (SPEC 7b, 7d)

    fn good_report() -> Vec<Result<Option<serde_json::Value>, String>> {
        vec![Ok(Some(serde_json::json!({"rugged": false, "creator": "c", "token": {"supply": 1.0e15}, "topHolders": [{"owner": "w1", "pct": 2.0}], "risks": [], "fileMeta": {"image": "i"}})))]
    }

    fn launch_buys(n: usize, tokens_m: f64, slot: u64, tag: &str) -> Vec<Trade> {
        (0..n).map(|i| Trade { mint: create().mint, user: format!("{tag}{i}xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx"), is_buy: true, sol: 0.0, tokens: tokens_m * 1e6, slot, signature: format!("{tag}-sig{i}"), recv_ms: 1, v_sol: 30.0, v_tokens: 1.073e9, real_sol: 0.0, ..Default::default() }).collect()
    }

    fn grade_rows(ctx: &Ctx, mint: &str) -> Vec<(String, String, String)> {
        decisions_of(ctx, mint, "launch-grade")
    }

    #[tokio::test]
    async fn small_launch_slot_buyers_are_logged_and_do_not_stop_the_buy() {
        let ctx = test_ctx(good_report(), false);
        let t = create();
        seed_busy_coin(&ctx, &t);
        let mut facts = clean_facts(&ctx, &t);
        facts.create_slot = Some(299_999_999);
        facts.launch_trades = launch_buys(2, 5.0, 299_999_999, "snipe"); // two sniped buys of 0.5% each
        observe_and_trade(ctx.clone(), t.clone(), now_ms() - 61_000, facts).await;
        assert!(opened_size(&ctx).is_some(), "two small first-block buyers no longer block the coin");
        let rows = grade_rows(&ctx, &t.mint);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].0, "pass");
        assert!(rows[0].2.contains("launch-slot wallet(s)") && rows[0].2.contains("could pull"), "the graded numbers are logged: {}", rows[0].2);
    }

    #[tokio::test]
    async fn a_launch_group_that_could_pull_over_16_sol_blocks_the_buy_and_the_numbers_are_logged() {
        let ctx = test_ctx(good_report(), false);
        let t = create();
        seed_busy_coin(&ctx, &t);
        let mut facts = clean_facts(&ctx, &t);
        facts.create_slot = Some(299_999_999);
        facts.launch_trades = launch_buys(10, 40.0, 299_999_999, "bundle"); // 10 wallets, 4% each = 40% of supply
        observe_and_trade(ctx.clone(), t.clone(), now_ms() - 61_000, facts).await;
        assert!(opened_size(&ctx).is_none(), "bought a coin whose launch group could dump");
        let rows = grade_rows(&ctx, &t.mint);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].0, "block");
        assert!(rows[0].2.contains("launch-slot wallet(s)"), "{}", rows[0].2);
        let why: String = ctx.db.with_conn(|c| c.query_row("SELECT reason FROM decisions WHERE mint=? AND stage='launch-grade'", [&t.mint], |r| r.get(0)).unwrap());
        assert!(why.starts_with("LAUNCH_"), "{why}");
    }

    #[tokio::test]
    async fn the_launch_grade_is_logged_for_a_coin_that_is_not_bought_too() {
        let ctx = test_ctx(good_report(), false);
        let t = create(); // no trades at all
        observe_and_trade(ctx.clone(), t.clone(), now_ms() - 61_000, clean_facts(&ctx, &t)).await;
        assert!(opened_size(&ctx).is_none());
        let rows = grade_rows(&ctx, &t.mint);
        assert_eq!(rows.len(), 1, "every coin that reaches the end of the watch gets its graded numbers recorded");
    }

    #[tokio::test]
    async fn the_watch_records_how_the_coin_ended_for_the_funder_reputation() {
        let ctx = test_ctx(good_report(), false);
        let t = create();
        seed_busy_coin(&ctx, &t);
        observe_and_trade(ctx.clone(), t.clone(), now_ms() - 61_000, clean_facts(&ctx, &t)).await;
        assert_eq!(ctx.db.creator_outcomes(&t.trader_public_key), (1, 0), "a busy coin that held its price did not die");
        ctx.trader.feed.stats.record_trade(now_ms()); // the feed is alive: trades are arriving for other coins
        let quiet = FeedMsg { mint: "QuietMint1111111111111111111111111111111111".into(), ..create() };
        ctx.trader.hold_feed(&quiet.mint, &quiet.bonding_curve_key);
        observe_and_trade(ctx.clone(), quiet.clone(), now_ms() - 61_000, clean_facts(&ctx, &quiet)).await;
        // the feed is delivering trades (the busy coin's), so a coin with none of its own counts as dead
        assert_eq!(ctx.db.creator_outcomes(&t.trader_public_key), (2, 1));
    }

    #[tokio::test]
    async fn a_mayhem_coin_is_blocked_at_the_cheap_stage_and_never_enters_through_any_lane() {
        let ctx = test_ctx(vec![], false);
        let mut t = create();
        t.is_mayhem_mode = true;
        let a = decide(ctx.shield.stage_a(&t));
        assert_eq!(a.block.as_ref().map(|b| b.code.as_str()), Some("MAYHEM_MODE"));
        let mut q = create();
        q.quote_mint = "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v".into();
        assert_eq!(decide(ctx.shield.stage_a(&q)).block.map(|b| b.code), Some("NON_SOL_QUOTE".to_string()));
        assert!(decide(ctx.shield.stage_a(&create())).block.map(|b| b.code != "MAYHEM_MODE" && b.code != "NON_SOL_QUOTE").unwrap_or(true));

        // a coin that only shows itself as mayhem in its trade events: the entry guard stops every lane
        let c = create();
        seed_busy_coin(&ctx, &c);
        ctx.trader.feed.store.add(Trade { mayhem: true, signature: "m1".into(), user: "someone".into(), ..ctx.trader.feed.store.snapshot(&c.mint)[0].clone() });
        let pick = Pick { mint: c.mint.clone(), symbol: c.symbol.clone(), creator: c.trader_public_key.clone(), curve_key: c.bonding_curve_key.clone(), score: 99.0, features: Default::default(), size_factor: 1.0 };
        for lane in ["momentum", "dip-40pct"] {
            assert_eq!(ctx.trader.try_enter(lane, &pick).await.unwrap_err(), "MAYHEM_MODE");
        }
        assert_eq!(ctx.db.position_count(), 0);
        let blocked: i64 = ctx.db.with_conn(|c| c.query_row("SELECT COUNT(*) FROM decisions WHERE reason='MAYHEM_MODE' AND stage='risk-gate'", [], |r| r.get(0)).unwrap());
        assert_eq!(blocked, 2);
    }

    #[tokio::test]
    async fn a_completed_or_migrated_curve_is_never_entered() {
        let ctx = test_ctx(vec![], false);
        let c = create();
        seed_busy_coin(&ctx, &c);
        let pick = Pick { mint: c.mint.clone(), symbol: c.symbol.clone(), creator: c.trader_public_key.clone(), curve_key: c.bonding_curve_key.clone(), score: 99.0, features: Default::default(), size_factor: 1.0 };
        ctx.trader.on_migration(&c.mint);
        assert_eq!(ctx.trader.try_enter("momentum", &pick).await.unwrap_err(), "CURVE_COMPLETE");
        assert_eq!(ctx.db.position_count(), 0);
    }

    #[test]
    fn global_fees_raise_the_model_only_when_higher_and_carry_the_block_0_tax() {
        let mut cfg = Config::from_json(include_str!("../../config.json")).unwrap();
        let same = crate::rpc::GlobalFees { fee_bps: 95, creator_fee_bps: 30, buyback_bps: 0, block0_tax_bps: 0, len: 1104 };
        let note = apply_global_fees(&mut cfg, &same);
        assert!((cfg.fees.model_pump_fun_pct_per_side - 1.25).abs() < 1e-12 && cfg.fees.block0_tax_bps == 0, "{note}");
        assert!(note.contains("block 0 tax is 0"));
        let higher = crate::rpc::GlobalFees { fee_bps: 125, creator_fee_bps: 50, buyback_bps: 10, block0_tax_bps: 300, len: 1104 };
        let note = apply_global_fees(&mut cfg, &higher);
        assert!((cfg.fees.model_pump_fun_pct_per_side - 1.75).abs() < 1e-12 && (cfg.fees.pump_fun_creator_pct_per_side - 0.5).abs() < 1e-12, "{note}");
        assert_eq!(cfg.fees.block0_tax_bps, 300);
        assert!(note.contains("block 0 tax is ON") && note.contains("raised"));
        let lower = crate::rpc::GlobalFees { fee_bps: 50, creator_fee_bps: 20, buyback_bps: 0, block0_tax_bps: 0, len: 1104 };
        apply_global_fees(&mut cfg, &lower);
        assert!((cfg.fees.model_pump_fun_pct_per_side - 1.75).abs() < 1e-12, "the higher value stays (SPEC fee rule)");
        assert_eq!(cfg.fees.block0_tax_bps, 0, "a tax that was switched off is read as off");
        assert!(cfg.validate().is_ok());
    }

    #[test]
    fn recorder_settings_are_checked_and_stored() {
        let db = Db::open(":memory:").unwrap();
        let c = save_recorder(&db, r#"{"retentionDays": 7, "maxMegabytes": 500}"#).unwrap();
        assert_eq!((c.enabled, c.retention_days, c.max_megabytes), (true, 7, 500));
        assert!(save_recorder(&db, r#"{"retentionDays": 0}"#).is_err());
        assert!(save_recorder(&db, r#"{"maxMegabytes": 10}"#).is_err());
        let off = save_recorder(&db, r#"{"enabled": false}"#).unwrap();
        assert!(!off.enabled && off.retention_days == 7, "unchanged values stay");
        let mut cfg = Config::from_json(include_str!("../../config.json")).unwrap();
        apply_user_overrides(&mut cfg, &db);
        assert!(!cfg.recorder.enabled && cfg.recorder.retention_days == 7);
    }

    // ---------------------------------------------------------------- deep-curve sprint lane (SPEC 6c)

    /// A coin that fills fast: `n` distinct buyers, the curve going from 10 to `end_real` SOL, the newest trade `last_slot_off`
    /// slots after the creation slot (1000). Constant product, so the numbers are a real curve.
    fn deep_coin(ctx: &Ctx, t: &FeedMsg, n: u64, end_real: f64, last_slot_off: u64) {
        ctx.trader.hold_feed(&t.mint, &t.bonding_curve_key);
        let now = now_ms();
        for i in 0..n {
            let real = 10.0 + (end_real - 10.0) * (i + 1) as f64 / n as f64;
            let v_sol = 30.0 + real;
            let slot = 1000 + (last_slot_off * (i + 1)) / n;
            ctx.trader.feed.store.add(Trade { mint: t.mint.clone(), user: format!("deepbuyer{i:03}xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx"), is_buy: true, sol: 1.0, tokens: 1.0e6, slot, signature: format!("deep{i}"), recv_ms: now - 20_000 + (i as i64) * 400, v_sol, v_tokens: 30.0 * 1.073e9 / v_sol, real_sol: real, ..Default::default() });
        }
    }

    fn sprint_rows(ctx: &Ctx, mint: &str) -> Vec<(String, String, String)> {
        decisions_of(ctx, mint, "sprint")
    }

    fn lane_positions(ctx: &Ctx, lane: &str) -> i64 {
        ctx.db.with_conn(|c| c.query_row("SELECT COUNT(*) FROM positions WHERE lane=?", [lane], |r| r.get(0)).unwrap())
    }

    #[tokio::test]
    async fn a_fast_filled_deep_coin_is_bought_in_the_sprint_lane_only() {
        let ctx = test_ctx(good_report(), false);
        let t = create();
        deep_coin(&ctx, &t, 40, 45.0, 70);
        let mut facts = clean_facts(&ctx, &t);
        facts.create_slot = Some(1000);
        facts.launch_trades = launch_buys(2, 5.0, 1000, "first"); // two small launch-slot buyers: they could pull well under 16 SOL
        sprint_watch_with(ctx.clone(), t.clone(), now_ms(), facts, 20, 5_000).await;
        assert_eq!(lane_positions(&ctx, "deep-sprint"), 1, "the sprint lane bought it");
        assert_eq!(lane_positions(&ctx, "momentum"), 0, "the main lane is untouched by the sprint lane");
        let rows = sprint_rows(&ctx, &t.mint);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].0, "pass");
        assert!(rows[0].2.contains("45.0 SOL in the curve") && rows[0].2.contains("buyer wallets") && rows[0].2.contains("launch-slot wallet(s)"), "{}", rows[0].2);
        // its own exits: SOL-reserve stops, not the main lane's percent stops
        let lane_cfg = ctx.trader.lane_cfg("deep-sprint");
        assert!(lane_cfg.exits.reserve_stops.is_some() && lane_cfg.exits.tranches.is_empty());
        assert!(ctx.trader.lane_cfg("momentum").exits.reserve_stops.is_none());
        // and its entry reserve was saved for the stops (and for a restart)
        let id: i64 = ctx.db.with_conn(|c| c.query_row("SELECT id FROM positions WHERE lane='deep-sprint'", [], |r| r.get(0)).unwrap());
        assert!(ctx.db.kv_get(&format!("entry_real:{id}")).is_some());
    }

    #[tokio::test]
    async fn the_sprint_lane_does_not_enter_a_shallow_young_few_buyer_or_launch_dump_coin_and_logs_why() {
        // too few buyers
        let ctx = test_ctx(good_report(), false);
        let t = create();
        deep_coin(&ctx, &t, 20, 45.0, 70);
        let mut facts = clean_facts(&ctx, &t);
        facts.create_slot = Some(1000);
        sprint_watch_with(ctx.clone(), t.clone(), now_ms(), facts, 20, 400).await;
        assert_eq!(lane_positions(&ctx, "deep-sprint"), 0);
        let rows = sprint_rows(&ctx, &t.mint);
        assert_eq!(rows.len(), 1);
        assert_eq!((rows[0].0.as_str(), rows[0].1.as_str()), ("block", "SPRINT_GATE"));
        assert!(rows[0].2.contains("20 buyer wallets (needs 30)"), "{}", rows[0].2);

        // plenty of buyers, but a launch-slot whale could pull more than 11 SOL
        let ctx = test_ctx(good_report(), false);
        let t = create();
        deep_coin(&ctx, &t, 40, 45.0, 70);
        let mut facts = clean_facts(&ctx, &t);
        facts.create_slot = Some(1000);
        facts.launch_trades = launch_buys(1, 300.0, 1000, "whale");
        sprint_watch_with(ctx.clone(), t.clone(), now_ms(), facts, 20, 400).await;
        assert_eq!(lane_positions(&ctx, "deep-sprint"), 0);
        let r = sprint_rows(&ctx, &t.mint);
        assert!(r[0].2.contains("could pull") || r[0].2.contains("one launch-slot wallet"), "{}", r[0].2);

        // too young: the coin got deep in under 40 slots ("every coin that got this deep in under 40 slots failed")
        let ctx = test_ctx(good_report(), false);
        let t = create();
        deep_coin(&ctx, &t, 40, 45.0, 30);
        let mut facts = clean_facts(&ctx, &t);
        facts.create_slot = Some(1000);
        sprint_watch_with(ctx.clone(), t.clone(), now_ms(), facts, 20, 400).await;
        assert_eq!(lane_positions(&ctx, "deep-sprint"), 0);
        assert!(sprint_rows(&ctx, &t.mint)[0].2.contains("30 slots old"));

        // a coin that never gets deep leaves no row at all (nothing to measure)
        let ctx = test_ctx(good_report(), false);
        let t = create();
        deep_coin(&ctx, &t, 40, 25.0, 70);
        let mut facts = clean_facts(&ctx, &t);
        facts.create_slot = Some(1000);
        sprint_watch_with(ctx.clone(), t.clone(), now_ms(), facts, 20, 400).await;
        assert!(sprint_rows(&ctx, &t.mint).is_empty());
    }

    #[tokio::test]
    async fn the_sprint_lane_respects_scam_shield_and_the_mayhem_exclusion() {
        // a mayhem coin that only shows itself in its trade events
        let ctx = test_ctx(good_report(), false);
        let t = create();
        deep_coin(&ctx, &t, 40, 45.0, 70);
        ctx.trader.feed.store.add(Trade { mayhem: true, signature: "mm".into(), user: "other".into(), ..ctx.trader.feed.store.snapshot(&t.mint)[0].clone() });
        let mut facts = clean_facts(&ctx, &t);
        facts.create_slot = Some(1000);
        sprint_watch_with(ctx.clone(), t.clone(), now_ms(), facts, 20, 400).await;
        assert_eq!(lane_positions(&ctx, "deep-sprint"), 0);
        // RugCheck danger flag blocks it even though every sprint rule holds
        let danger = serde_json::json!({"rugged": false, "creator": "c", "token": {"supply": 1.0e15}, "topHolders": [], "risks": [{"name": "Freeze Authority still enabled", "level": "danger"}], "fileMeta": {"image": "i"}});
        let ctx = test_ctx(vec![Ok(Some(danger))], false);
        let t = create();
        deep_coin(&ctx, &t, 40, 45.0, 70);
        let mut facts = clean_facts(&ctx, &t);
        facts.create_slot = Some(1000);
        sprint_watch_with(ctx.clone(), t.clone(), now_ms(), facts, 20, 600).await;
        assert_eq!(lane_positions(&ctx, "deep-sprint"), 0, "Scam Shield has the last word");
    }

    // ---------------------------------------------------------------- strategy lanes, live watcher (SPEC 6d)

    /// Put a scripted market into the trade store as if it had been traded live: the coin is `age_secs` old now.
    fn seed_market(ctx: &Ctx, t: &FeedMsg, age_secs: i64, build: impl FnOnce(&mut crate::replay::Sim)) -> i64 {
        let t0 = now_ms() - age_secs * 1000;
        let mut sim = crate::replay::Sim::new(&t.mint);
        build(&mut sim);
        sim.out.sort_by_key(|e| e.0);
        ctx.trader.hold_feed(&t.mint, &t.bonding_curve_key);
        for (i, (o, tr)) in sim.out.iter().enumerate() {
            ctx.trader.feed.store.add(Trade { recv_ms: t0 + o, slot: 1002 + (*o / 400) as u64 + i as u64, signature: format!("lane-{i}"), ..tr.clone() });
        }
        t0
    }

    fn lane_rows(ctx: &Ctx, mint: &str, lane: &str) -> Vec<(String, String, String)> {
        decisions_of(ctx, mint, &format!("lane:{lane}"))
    }

    fn lane_facts(ctx: &Ctx, t: &FeedMsg) -> ChainFacts {
        let mut f = clean_facts(ctx, t);
        f.create_slot = Some(999);
        f
    }

    use crate::strategies::testmarkets::{climb_to_55, crowd_5min, second_wave_market};

    #[tokio::test]
    async fn grad_confirm_buys_in_its_own_lane_only_after_the_hold_and_the_shared_veto_passes() {
        let ctx = test_ctx(good_report(), false);
        let t = create();
        let t0 = seed_market(&ctx, &t, 170, |s| {
            climb_to_55(s);
            for i in 0..14 {
                s.trade(100.0 + i as f64 * 6.0, &format!("h{i:02}"), true, 0.25);
            }
        });
        strategy_watch_with(ctx.clone(), t.clone(), t0, lane_facts(&ctx, &t), 20, 700).await;
        assert_eq!(lane_positions(&ctx, "grad-confirm"), 1, "{:?}", lane_rows(&ctx, &t.mint, "grad-confirm"));
        for other in ["momentum", "early-crowd", "breakout", "second-wave", "deep-sprint", "dip-40pct"] {
            assert_eq!(lane_positions(&ctx, other), 0, "{other} stays out of it");
        }
        let rows = lane_rows(&ctx, &t.mint, "grad-confirm");
        assert_eq!((rows[0].0.as_str(), rows[0].2.contains("held above 55%")), ("pass", true), "{rows:?}");
        // its own exits: progress-based stop, 45 minute hold, no percent ladder
        let c = ctx.trader.lane_cfg("grad-confirm");
        assert_eq!(c.exits.max_hold_seconds, 2700);
        assert!((c.exits.reserve_stops.unwrap().below_entry_sol - 17.0).abs() < 1e-9, "20 points of 85 SOL");
        // the fill drift of this signal is in the log
        assert_eq!(ctx.db.with_conn(|c| c.query_row("SELECT COUNT(*) FROM fill_drift WHERE lane='grad-confirm'", [], |r| r.get::<_, i64>(0)).unwrap()), 1);
        // the closing row of the other lanes says why they did not enter
        assert!(lane_rows(&ctx, &t.mint, "early-crowd")[0].2.contains("Not entered"));
    }

    #[tokio::test]
    async fn a_lane_that_is_switched_off_or_paused_never_enters_and_a_dead_feed_enters_nothing() {
        let ctx = test_ctx(good_report(), false);
        let t = create();
        let t0 = seed_market(&ctx, &t, 170, |s| {
            climb_to_55(s);
            for i in 0..14 {
                s.trade(100.0 + i as f64 * 6.0, &format!("h{i:02}"), true, 0.25);
            }
        });
        ctx.trader.set_lane_enabled("grad-confirm", false).unwrap();
        strategy_watch_with(ctx.clone(), t.clone(), t0, lane_facts(&ctx, &t), 20, 700).await;
        assert_eq!(lane_positions(&ctx, "grad-confirm"), 0, "switched off");
        // the same coin, lane back on but paused by the auto-pause
        ctx.trader.set_lane_enabled("grad-confirm", true).unwrap();
        ctx.trader.pause_lane("grad-confirm", "test pause");
        strategy_watch_with(ctx.clone(), t.clone(), t0, lane_facts(&ctx, &t), 20, 700).await;
        assert_eq!(lane_positions(&ctx, "grad-confirm"), 0, "paused");
        // even a direct entry attempt is refused (the last line of defence is in try_enter)
        let pick = Pick { mint: t.mint.clone(), symbol: "X".into(), creator: t.trader_public_key.clone(), curve_key: t.bonding_curve_key.clone(), score: 0.0, features: EntryFeatures::default(), size_factor: 1.0 };
        assert_eq!(ctx.trader.try_enter("grad-confirm", &pick).await.unwrap_err(), "LANE_PAUSED");
        ctx.trader.resume_lane("grad-confirm");
        ctx.trader.set_lane_enabled("grad-confirm", false).unwrap();
        assert_eq!(ctx.trader.try_enter("grad-confirm", &pick).await.unwrap_err(), "LANE_OFF");
        // the feed is down: nothing is judged and nothing is bought (the watch times out without entering)
        let ctx2 = test_ctx(good_report(), false);
        let t2 = create();
        let t02 = seed_market(&ctx2, &t2, 170, |s| {
            climb_to_55(s);
            for i in 0..14 {
                s.trade(100.0 + i as f64 * 6.0, &format!("h{i:02}"), true, 0.25);
            }
        });
        ctx2.mon.last_msg_ms.store(1, Ordering::Relaxed);
        ctx2.mon.connected.store(false, Ordering::Relaxed);
        ctx2.mon.down_since_ms.store(now_ms() - 6000, Ordering::Relaxed);
        let c3 = ctx2.clone();
        let fut = strategy_watch_with(c3, t2.clone(), t02, lane_facts(&ctx2, &t2), 20, 100_000);
        let _ = tokio::time::timeout(Duration::from_millis(300), fut).await;
        assert_eq!(lane_positions(&ctx2, "grad-confirm"), 0, "no entries while the feed is down");
    }

    #[tokio::test]
    async fn the_shared_scam_shield_veto_stops_every_strategy_lane_even_when_its_own_rules_say_enter() {
        let danger = serde_json::json!({"rugged": false, "creator": "c", "token": {"supply": 1.0e15}, "topHolders": [], "risks": [{"name": "Freeze Authority still enabled", "level": "danger"}], "fileMeta": {"image": "i"}});
        let ctx = test_ctx(vec![Ok(Some(danger))], false);
        let t = create();
        let t0 = seed_market(&ctx, &t, 170, |s| {
            climb_to_55(s);
            for i in 0..14 {
                s.trade(100.0 + i as f64 * 6.0, &format!("h{i:02}"), true, 0.25);
            }
        });
        strategy_watch_with(ctx.clone(), t.clone(), t0, lane_facts(&ctx, &t), 20, 700).await;
        assert_eq!(lane_positions(&ctx, "grad-confirm"), 0);
        let rows = lane_rows(&ctx, &t.mint, "grad-confirm");
        assert_eq!((rows[0].0.as_str(), rows[0].1.as_str()), ("block", "LANE_VETO"), "{rows:?}");
        assert!(rows[0].2.contains("RugCheck"), "{}", rows[0].2);
        // a launch-slot whale (the S12 insider gate) blocks it too
        let ctx = test_ctx(good_report(), false);
        let t = create();
        let t0 = seed_market(&ctx, &t, 170, |s| {
            climb_to_55(s);
            for i in 0..14 {
                s.trade(100.0 + i as f64 * 6.0, &format!("h{i:02}"), true, 0.25);
            }
        });
        let mut facts = lane_facts(&ctx, &t);
        facts.launch_trades = launch_buys(1, 400.0, 999, "whale");
        strategy_watch_with(ctx.clone(), t.clone(), t0, facts, 20, 700).await;
        assert_eq!(lane_positions(&ctx, "grad-confirm"), 0, "the creation-block insider gate");
        assert!(lane_rows(&ctx, &t.mint, "grad-confirm")[0].2.contains("launch-grade") || lane_rows(&ctx, &t.mint, "grad-confirm")[0].2.to_lowercase().contains("pre-buy"), "{:?}", lane_rows(&ctx, &t.mint, "grad-confirm"));
        // a creator on the blacklist: early crowd refuses on reputation
        let ctx = test_ctx(good_report(), false);
        let t = create();
        ctx.db.blacklist_creator(&t.trader_public_key, "rugged before", now_ms());
        let t0 = seed_market(&ctx, &t, 301, crowd_5min);
        strategy_watch_with(ctx.clone(), t.clone(), t0, lane_facts(&ctx, &t), 20, 700).await;
        assert_eq!(lane_positions(&ctx, "early-crowd"), 0);
        assert!(lane_rows(&ctx, &t.mint, "early-crowd")[0].2.contains("reputation"), "{:?}", lane_rows(&ctx, &t.mint, "early-crowd"));
    }

    #[tokio::test]
    async fn early_crowd_enters_with_21_traders_at_5_minutes_and_not_with_20() {
        let ctx = test_ctx(good_report(), false);
        let t = create();
        let t0 = seed_market(&ctx, &t, 301, crowd_5min);
        strategy_watch_with(ctx.clone(), t.clone(), t0, lane_facts(&ctx, &t), 20, 700).await;
        assert_eq!(lane_positions(&ctx, "early-crowd"), 1, "{:?}", lane_rows(&ctx, &t.mint, "early-crowd"));
        let c = ctx.trader.lane_cfg("early-crowd");
        assert_eq!((c.exits.hard_stop_pct, c.exits.max_hold_seconds, c.exits.ladder_trails.len()), (-30.0, 900, 2));
        let ctx = test_ctx(good_report(), false);
        let t = create();
        let t0 = seed_market(&ctx, &t, 301, |s| {
            for i in 0..20 {
                s.trade(8.0 + i as f64 * 14.0, &format!("c{i:02}"), true, 1.0);
            }
        });
        strategy_watch_with(ctx.clone(), t.clone(), t0, lane_facts(&ctx, &t), 20, 700).await;
        assert_eq!(lane_positions(&ctx, "early-crowd"), 0);
        let rows = lane_rows(&ctx, &t.mint, "early-crowd");
        assert!(rows[0].2.contains("20 traders") && rows[0].2.contains("needs 21"), "{rows:?}");
    }

    #[tokio::test]
    async fn a_blocking_graded_signal_stops_a_lane_that_wanted_in_and_the_rule_is_named() {
        let ctx = test_ctx_signals(good_report(), false, true);
        let t = create();
        let t0 = seed_market(&ctx, &t, 30, |s| {
            for i in 0..10 {
                s.trade(1.0 + i as f64 * 1.8, &format!("a{i:02}"), true, 1.5); // over 2x in 17 s with no sells
            }
        });
        let _ = t0;
        // the same scripted market that the lanes enter with the signals off: a one-way launch (no sells, over 2x in 20 s) is a bundle
        let trades = ctx.trader.feed.store.snapshot(&t.mint);
        let sigs = coin_signals(&ctx, &t, &trades, &ChainFacts::default(), t0, now_ms());
        let names: Vec<&str> = sigs.iter().map(|s| s.name).collect();
        assert_eq!(names.len(), 8, "every signal is measured on every coin: {names:?}");
        let one_way = sigs.iter().find(|s| s.name == "one_way_launch").unwrap();
        assert!(one_way.flag && one_way.block, "{one_way:?}");
        assert!(crate::signals::first_block(&sigs).unwrap().0 == "SIGNAL_ONE_WAY_LAUNCH");
        // switched off, nothing is measured
        let off = test_ctx_signals(good_report(), false, false);
        assert!(coin_signals(&off, &t, &trades, &ChainFacts::default(), t0, now_ms()).is_empty());
    }

    /// A scripted node for the holder reads: a balance and a first-funding time per wallet, and a count of the calls made.
    struct ScriptedNode {
        bal: std::collections::HashMap<String, u64>,
        funded: std::collections::HashMap<String, i64>,
        calls: AtomicU32,
    }

    #[async_trait::async_trait]
    impl crate::holder_checks::HolderRpc for ScriptedNode {
        async fn balance_lamports(&self, owner: &str) -> Result<u64, String> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.bal.get(owner).copied().ok_or_else(|| "rpc error: no such wallet".to_string())
        }
        async fn first_funding(&self, wallet: &str, _h: u32) -> Result<(String, String, i64, u64), String> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.funded.get(wallet).map(|ms| ("ok".to_string(), "F".to_string(), *ms, 1_000_000_000u64)).ok_or_else(|| "rpc error: no such wallet".to_string())
        }
    }

    fn facts_with_holders(n: usize) -> ChainFacts {
        let mut f = ChainFacts::default();
        for i in 0..n {
            f.holders.push(crate::shield::rules::Holder { owner: format!("H{i}"), pct: 2.0 - i as f64 * 0.2, insider: false });
        }
        f
    }

    #[tokio::test]
    async fn the_holder_signals_are_measured_only_at_a_lane_decision_and_block_on_similar_balances_and_one_funding_hour() {
        let t = create();
        let h = 3_600_000i64;
        let bal: std::collections::HashMap<String, u64> = (0..5).map(|i| (format!("H{i}"), 1_500_000_000 + i as u64 * 5_000_000)).collect();
        let funded: std::collections::HashMap<String, i64> = (0..5).map(|i| (format!("H{i}"), now_ms() - 100 * h + i as i64 * 600_000)).collect();
        let node = Arc::new(ScriptedNode { bal, funded, calls: AtomicU32::new(0) });
        let ctx = test_ctx_holders(good_report(), false, true, Some(node.clone()));
        let trades = vec![Trade { mint: t.mint.clone(), is_buy: true, sol: 1.0, tokens: 1e6, recv_ms: now_ms() - 5_000, v_sol: 40.0, v_tokens: 1e9, real_sol: 10.0, ..Default::default() }];
        let facts = facts_with_holders(8);
        // the cheap pass every coin gets: no node call, both signals "not measured"
        let cheap = coin_signals(&ctx, &t, &trades, &facts, now_ms() - 60_000, now_ms());
        assert_eq!(node.calls.load(Ordering::SeqCst), 0);
        for n in ["holder_similarity", "funding_cluster"] {
            assert!(!cheap.iter().find(|s| s.name == n).unwrap().measured, "{n}");
        }
        // at the decision point: measured, and both block (5 balances within 0.05 SOL, 5 coins funded within 40 minutes)
        let sigs = coin_signals_at_decision(&ctx, &t, &trades, &facts, now_ms() - 60_000, now_ms()).await;
        let sim = sigs.iter().find(|s| s.name == "holder_similarity").unwrap();
        let fun = sigs.iter().find(|s| s.name == "funding_cluster").unwrap();
        assert!(sim.measured && sim.block && fun.measured && fun.block, "{sim:?} {fun:?}");
        assert_eq!(crate::signals::first_block(&sigs).unwrap().0, "SIGNAL_HOLDER_SIMILARITY");
        assert_eq!(node.calls.load(Ordering::SeqCst), 10, "5 balances and 5 funding reads, never more than the top 5");
        let rows = decisions_of(&ctx, &t.mint, "signals");
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!(rows[0].0, "block");
        // asked again (a second lane wants the coin): answered from the cache, no new calls and no second log row
        coin_signals_at_decision(&ctx, &t, &trades, &facts, now_ms() - 60_000, now_ms()).await;
        assert_eq!(node.calls.load(Ordering::SeqCst), 10);
        assert_eq!(decisions_of(&ctx, &t.mint, "signals").len(), 1);
    }

    #[tokio::test]
    async fn unknown_holder_data_never_blocks_and_is_written_to_the_log() {
        let t = create();
        // the node knows nothing about these wallets: every read fails
        let node = Arc::new(ScriptedNode { bal: Default::default(), funded: Default::default(), calls: AtomicU32::new(0) });
        let ctx = test_ctx_holders(good_report(), false, true, Some(node));
        let trades = vec![Trade { mint: t.mint.clone(), is_buy: true, sol: 1.0, tokens: 1e6, recv_ms: now_ms() - 5_000, v_sol: 40.0, v_tokens: 1e9, real_sol: 10.0, ..Default::default() }];
        let sigs = coin_signals_at_decision(&ctx, &t, &trades, &facts_with_holders(6), now_ms() - 60_000, now_ms()).await;
        assert!(!sigs.iter().any(|s| s.name.starts_with("holder_") && s.block) && !sigs.iter().any(|s| s.name == "funding_cluster" && s.block));
        assert!(!sigs.iter().find(|s| s.name == "funding_cluster").unwrap().measured);
        let unknown = decisions_of(&ctx, &t.mint, "lane-holder-checks");
        assert_eq!(unknown.len(), 1, "{unknown:?}");
        assert!(unknown[0].2.contains("unknown never blocks"), "{unknown:?}");
    }


    // ---------------------------------------------------------------- SPEC 6e

    #[tokio::test]
    async fn a_beta_of_an_active_meta_is_bought_through_the_live_watcher_and_a_vamp_is_not() {
        let meta_ctx = |vamp: Option<&str>| crate::meta::MetaCtx { theme: "cyber".into(), label: "cyber".into(), active: true, coins: 4, is_runner: false, runner_mint: "RUNNERMINT".into(), runner_symbol: "CYBER".into(), runner_mcap_sol: 900.0, runner_peak_mcap_sol: 950.0, runner_drop_pct: 3.0, coin_mcap_sol: 40.0, vamp_by: vamp.map(String::from) };
        for (vamp, want) in [(None, 1), (Some("BETTER"), 0)] {
            let ctx = test_ctx(good_report(), false);
            let t = create();
            let t0 = seed_market(&ctx, &t, 100, |s| {
                for i in 0..4 {
                    s.trade(10.0 + i as f64 * 10.0, &format!("a{i:02}"), true, 0.3);
                }
                for i in 0..10 {
                    s.trade(62.0 + i as f64 * 3.5, &format!("b{i:02}"), true, 0.3);
                }
            });
            let mut d = crate::meta::Detected::default();
            d.ctx.insert(t.mint.clone(), meta_ctx(vamp));
            ctx.trader.metas.store(d, now_ms());
            strategy_watch_with(ctx.clone(), t.clone(), t0, lane_facts(&ctx, &t), 20, 700).await;
            assert_eq!(lane_positions(&ctx, "meta-beta"), want, "{:?}", lane_rows(&ctx, &t.mint, "meta-beta"));
            if want == 1 {
                assert_eq!(ctx.db.kv_get(&format!("meta-runner:meta-beta:{}", t.mint)).as_deref(), Some("RUNNERMINT"), "the exit rule needs to know whose runner it was");
            } else {
                assert!(lane_rows(&ctx, &t.mint, "meta-beta").iter().all(|r| r.0 != "pass"));
            }
        }
    }

    #[tokio::test]
    async fn the_meta_tick_clusters_live_coins_and_marks_the_runner() {
        let ctx = test_ctx(good_report(), false);
        let now = now_ms();
        for (i, (mint, sym, name, big)) in [("MA", "CYBER", "Cyber Security", 4.0), ("MB", "CYBERDOG", "Cyber Dog", 0.6), ("MC", "CYBRCAT", "Cyber Cat", 0.5), ("MD", "PEPE", "Frog", 0.5)].iter().enumerate() {
            ctx.trader.hold_feed(mint, "C");
            ctx.trader.metas.register(mint, sym, name, now - 600_000);
            let mut sim = crate::replay::Sim::new(mint);
            for k in 0..14 {
                sim.trade(k as f64, &format!("w{i}{k}"), true, *big);
            }
            for (j, (o, tr)) in sim.out.iter().enumerate() {
                ctx.trader.feed.store.add(Trade { recv_ms: now - 590_000 + o, slot: 1000 + j as u64, signature: format!("m{i}-{j}"), ..tr.clone() });
            }
        }
        meta_tick(&ctx, now);
        let views = ctx.trader.metas.views();
        assert_eq!(views.len(), 1, "{views:?}");
        assert_eq!((views[0].label.as_str(), views[0].runner_symbol.as_str(), views[0].coins.len()), ("cyber", "CYBER", 3));
        assert!(views[0].active, "volume {}", views[0].volume_sol);
        let beta = ctx.trader.metas.ctx_for("MB").unwrap();
        assert!(!beta.is_runner && beta.runner_mint == "MA");
        assert!(ctx.trader.metas.ctx_for("MD").is_none());
        // the dashboard gets it as one event
        let snap = ctx.hub.snapshot();
        assert!(snap.iter().any(|e| matches!(e, EngineEvent::Market(v) if v.metas.len() == 1)));
    }

    #[tokio::test]
    async fn the_market_tick_reads_the_sol_trend_the_trench_and_our_lanes_sets_cold_and_logs_it() {
        let ctx = test_ctx(good_report(), false);
        let now = 40 * 86_400_000i64;
        let day = 86_400_000i64;
        // SOL fell: 100 seven days ago, 92 a day ago, 85 now (own samples; a replay does not fetch)
        ctx.db.kv_set("sol.samples", &serde_json::to_string(&vec![(now - 7 * day, 100.0), (now - 4 * day, 97.0), (now - day, 92.0), (now - 60_000, 85.0)]).unwrap());
        // the trench: 300 older coins that often got far, 20 recent coins that did not
        let mut coins: Vec<crate::market_mode::TrenchCoin> = (0..300).map(|i| crate::market_mode::TrenchCoin { mint: format!("old{i}"), created_ms: now - 8 * 3_600_000 - i * 14 * 60_000, peak_real_sol: if i % 5 == 0 { 35.0 } else { 3.0 }, peak_mcap_sol: 100.0 }).collect();
        coins.extend((0..20).map(|i| crate::market_mode::TrenchCoin { mint: format!("new{i}"), created_ms: now - 50 * 60_000 - i * 17 * 60_000, peak_real_sol: 3.0, peak_mcap_sol: 30.0 }));
        crate::market_mode::trench_put(&ctx.db, &coins, now);
        assert_eq!(ctx.trader.market_mode(), crate::market_mode::Mode::Normal);
        market_tick(&ctx, now).await;
        assert_eq!(ctx.trader.market_mode(), crate::market_mode::Mode::Cold);
        assert!(ctx.trader.mode_pauses("quick-scalp"));
        // the reasons are on the dashboard event, in the journal, and in the mode log that feeds the Days note
        let snap = ctx.hub.snapshot();
        let v = snap.iter().find_map(|e| if let EngineEvent::Market(v) = e { Some(v.clone()) } else { None }).expect("a market event");
        assert_eq!(v.mode, crate::market_mode::Mode::Cold);
        assert!(v.size_mult == 0.5 && v.open_mult == 0.5 && v.paused_lanes.contains(&"quick-scalp".to_string()));
        assert!(v.factors.iter().any(|f| f.points < 0.0 && f.text.contains("SOL 24 h")), "{:?}", v.factors);
        let notes = crate::learning::notes_all(&ctx.db);
        assert!(notes.iter().any(|n| n.1 == "market-mode" && n.2.contains("Market mode is now cold")), "{notes:?}");
        let log = crate::market_mode::mode_log_between(&ctx.db, 0, now + 1000);
        assert_eq!(log.len(), 1);
        assert_eq!(log[0].mode, crate::market_mode::Mode::Cold);
        // a second reading with the same mode does not repeat the entry
        market_tick(&ctx, now + 600_000).await;
        assert_eq!(crate::market_mode::mode_log_between(&ctx.db, 0, now + 700_000).len(), 1);
    }

    #[test]
    fn the_days_note_in_obsidian_lists_the_market_mode_changes_and_the_lanes_per_mode() {
        let db = Arc::new(Db::open(":memory:").unwrap());
        let r = crate::market_mode::evaluate(&crate::config::MarketModeCfg::default(), &crate::market_mode::Inputs { sol_24h_pct: Some(-9.0), sol_7d_pct: Some(-20.0), ..Default::default() });
        crate::market_mode::mode_log_put(&db, now_ms(), &r);
        let lm = crate::market_mode::by_mode(&[("quick-scalp".into(), "cold".into(), -0.1)]);
        let note = crate::vault::render_day(&crate::vault::DayData { date: "2026-11-29".into(), modes: crate::market_mode::mode_log_between(&db, 0, now_ms() + 10), lane_modes: lm, trades: vec![], seen: 0, blocked: 0, scored: 0, picked: 0, bought: 0, mayhem: 0, non_sol: 0 });
        assert!(note.contains("## Market mode") && note.contains("cold (-2 points)") && note.contains("SOL 24 h"), "{note}");
        assert!(note.contains("| quick-scalp | cold | 1 | 0 |"), "{note}");
    }

    #[tokio::test]
    async fn breakout_and_second_wave_enter_through_the_live_watcher() {
        let ctx = test_ctx(good_report(), false);
        let t = create();
        let t0 = seed_market(&ctx, &t, 85, |s| {
            for i in 0..80 {
                s.trade(5.0 + i as f64, &format!("a{i:02}"), true, 0.4);
            }
            s.trade(84.5, "jump", true, 3.0);
        });
        strategy_watch_with(ctx.clone(), t.clone(), t0, lane_facts(&ctx, &t), 20, 700).await;
        assert_eq!(lane_positions(&ctx, "breakout"), 1, "{:?}", lane_rows(&ctx, &t.mint, "breakout"));
        assert_eq!(ctx.trader.lane_cfg("breakout").exits.trailing_stop_pct, 10.0);
        let ctx = test_ctx(good_report(), false);
        let t = create();
        let t0 = seed_market(&ctx, &t, 140, |s| second_wave_market(s, 6));
        strategy_watch_with(ctx.clone(), t.clone(), t0, lane_facts(&ctx, &t), 20, 700).await;
        assert_eq!(lane_positions(&ctx, "second-wave"), 1, "{:?}", lane_rows(&ctx, &t.mint, "second-wave"));
        let c = ctx.trader.lane_cfg("second-wave");
        assert_eq!((c.exits.tranches.len(), c.exits.tranches[0].at_pct, c.exits.tranches[0].sell_pct, c.exits.trailing_stop_pct, c.exits.hard_stop_pct), (1, 50.0, 50.0, 15.0, -25.0));
    }

    /// A coin traded live on the program-wide feed (nobody holds it: no per-coin subscription), `age_secs` old now.
    fn seed_program_wide(ctx: &Ctx, t: &FeedMsg, age_secs: i64, build: impl FnOnce(&mut crate::replay::Sim)) -> i64 {
        ctx.trader.feed.store.set_all(true);
        let t0 = now_ms() - age_secs * 1000;
        let mut sim = crate::replay::Sim::new(&t.mint);
        build(&mut sim);
        sim.out.sort_by_key(|e| e.0);
        for (i, (o, tr)) in sim.out.iter().enumerate() {
            ctx.trader.feed.store.add(Trade { recv_ms: t0 + o, slot: 1002 + (*o / 400) as u64 + i as u64, signature: format!("pw-{i}"), ..tr.clone() });
        }
        t0
    }

    /// Small buys every 100 s so the coin never goes quiet for the 4 minute idle rule.
    fn keep_alive(s: &mut crate::replay::Sim, from: f64, to: f64) {
        let mut x = from;
        let mut i = 0;
        while x < to {
            s.trade(x, &format!("k{i:02}"), true, 0.05);
            x += 100.0;
            i += 1;
        }
    }

    #[test]
    fn transient_vetoes_are_retried_a_few_times_while_the_watch_lasts_permanent_ones_are_not() {
        let now = 1_000_000;
        let until = now + 10 * 60_000;
        for why in ["Scam Shield pre-buy: WASH_VOLUME", "Scam Shield signal VOLUME: thin", "Scam Shield: RugCheck / on-chain check (RPC_FAIL)", "X Monitor block: x"] {
            assert_eq!(veto_retry_at(why, 0, now, until), Some(now + VETO_RETRY_GAP_MS), "{why}");
            assert_eq!(veto_retry_at(why, VETO_RETRY_MAX, now, until), None, "gives up after a few tries");
            assert_eq!(veto_retry_at(why, 0, until - 1000, until), None, "no retry when the watch is about to end");
        }
        for why in ["Creator rule: serial launcher", "Scam Shield pre-buy: BUNDLE", "Scam Shield: MINT_AUTHORITY"] {
            assert_eq!(veto_retry_at(why, 0, now, until), None, "{why}");
        }
    }

    #[tokio::test]
    async fn a_verdict_that_arrives_while_the_coin_is_being_evaluated_is_not_lost() {
        let ctx = test_ctx(good_report(), false);
        let t = create();
        let t0 = now_ms();
        life_register(&ctx, &t, t0, ShieldVerdict::Pending, t0 + 60_000);
        // what life_tick does at the start of an evaluation
        let mut c = ctx.life.lock().unwrap().remove(&t.mint).unwrap();
        ctx.life_inflight.lock().unwrap().insert(t.mint.clone(), None);
        assert_eq!(life_count(&ctx), 1, "the coin in flight still counts");
        // the chain stage of process_token finishes meanwhile
        life_set_verdict(&ctx, &t.mint, ShieldVerdict::Passed(Box::new(lane_facts(&ctx, &t))));
        let parked = ctx.life_inflight.lock().unwrap().remove(&t.mint).flatten();
        assert!(parked.is_some(), "the verdict was dropped");
        merge_parked_verdict(&mut c, parked);
        assert!(matches!(c.shield, ShieldVerdict::Passed(_)));
        // a coin that is already blocked stays blocked against a later pass
        c.shield = ShieldVerdict::Blocked("X".into());
        merge_parked_verdict(&mut c, Some(ShieldVerdict::Pending));
        assert!(matches!(c.shield, ShieldVerdict::Blocked(_)));
    }

    async fn run_book(ctx: &Arc<Ctx>, mint: &str) {
        for _ in 0..30 {
            tokio::time::sleep(Duration::from_millis(20)).await;
            if !life_tick(ctx, mint, now_ms()).await {
                break;
            }
        }
    }

    #[tokio::test]
    async fn grad_confirm_and_second_wave_trigger_minutes_after_launch_through_the_lifecycle_book() {
        // grad-confirm: quiet for 8 minutes, then climbs to 55% and holds it: entered about 11 minutes after launch
        let ctx = test_ctx(good_report(), false);
        let t = create();
        let t0 = seed_program_wide(&ctx, &t, 700, |s| {
            keep_alive(s, 5.0, 480.0);
            for i in 0..30 {
                s.trade(500.0 + i as f64 * 3.0, &format!("g{i:02}"), true, 1.6);
            }
            for i in 0..14 {
                s.trade(600.0 + i as f64 * 6.0, &format!("h{i:02}"), true, 0.25);
            }
        });
        assert_eq!(ctx.trader.feed.store.held(), 0, "no per-coin subscription: the program-wide feed carried the trades");
        let life = ctx.trader.feed.store.life(&t.mint).unwrap();
        assert!(life.progress_pct() > 55.0 && life.unique_buyers() >= 44, "{}", life.progress_pct());
        life_register(&ctx, &t, t0, ShieldVerdict::Passed(Box::new(lane_facts(&ctx, &t))), now_ms() + 60_000);
        run_book(&ctx, &t.mint).await;
        assert_eq!(lane_positions(&ctx, "grad-confirm"), 1, "{:?}", lane_rows(&ctx, &t.mint, "grad-confirm"));

        // second-wave: ran 2x+ in minute one, gave it back, buyers return at minute 11
        let ctx = test_ctx(good_report(), false);
        let t = create();
        let t0 = seed_program_wide(&ctx, &t, 700, |s| {
            for i in 0..10 {
                s.trade(5.0 + i as f64 * 3.0, &format!("a{i:02}"), true, 3.0);
            }
            for i in 0..10 {
                s.trade(40.0 + i as f64 * 5.0, &format!("d{i:02}"), false, 2.7);
            }
            keep_alive(s, 120.0, 660.0);
            for i in 0..6 {
                s.trade(672.0 + i as f64 * 4.0, &format!("n{i:02}"), true, 0.6);
            }
        });
        life_register(&ctx, &t, t0, ShieldVerdict::Passed(Box::new(lane_facts(&ctx, &t))), now_ms() + 60_000);
        run_book(&ctx, &t.mint).await;
        assert_eq!(lane_positions(&ctx, "second-wave"), 1, "{:?}", lane_rows(&ctx, &t.mint, "second-wave"));
    }


    // ---------------------------------------------------------------- learning mode: the paper explorer

    fn busy_coin(ctx: &Ctx, t: &FeedMsg, age_secs: i64) -> i64 {
        seed_program_wide(ctx, t, age_secs, |s| {
            for i in 0..40 {
                s.trade(3.0 + i as f64 * 10.0, &format!("e{i:02}"), i % 5 != 4, 0.4);
            }
            keep_alive(s, 420.0, age_secs as f64 - 20.0);
        })
    }

    fn other_coin(t: &FeedMsg, n: u32) -> FeedMsg {
        let mut x = t.clone();
        x.mint = format!("ExplorerTestMint{n:02}1111111111111111111111111111");
        x.bonding_curve_key = format!("ExplorerTestCurve{n:02}1111111111111111111111111111");
        x
    }

    #[tokio::test]
    async fn the_explorer_enters_a_busy_coin_that_only_soft_rules_blocked_and_the_main_lanes_never_do() {
        let ctx = test_ctx(good_report(), false);
        let t = create();
        let t0 = busy_coin(&ctx, &t, 700);
        life_register(&ctx, &t, t0, ShieldVerdict::Soft("METADATA_URI".into(), Box::new(lane_facts(&ctx, &t))), now_ms() + 60_000);
        run_book(&ctx, &t.mint).await;
        assert_eq!(lane_positions(&ctx, "explorer"), 1, "{:?}", lane_rows(&ctx, &t.mint, "explorer"));
        for lane in ["momentum", "grad-confirm", "second-wave", "breakout", "early-crowd", "deep-sprint"] {
            assert_eq!(lane_positions(&ctx, lane), 0, "{lane} may never enter a coin Scam Shield blocked");
        }
        // the compact feature vector and the soft reason were stored with the trade
        let (n, soft): (i64, String) = ctx.db.with_conn(|c| {
            let n = c.query_row("SELECT COUNT(*) FROM lm_samples WHERE lane='explorer'", [], |r| r.get(0)).unwrap();
            let json: String = c.query_row("SELECT json FROM trade_features LIMIT 1", [], |r| r.get(0)).unwrap();
            let v: serde_json::Value = serde_json::from_str(&json).unwrap();
            (n, v["extra"]["softBlock"].as_str().unwrap_or("").to_string())
        });
        assert_eq!(n, 1);
        assert_eq!(soft, "METADATA_URI");
        // the explorer's own exits and a size that passes the fee gate
        let c = ctx.trader.lane_cfg("explorer");
        assert_eq!((c.exits.tranches[0].at_pct, c.exits.tranches[0].sell_pct, c.exits.trailing_stop_pct, c.exits.hard_stop_pct, c.exits.max_hold_seconds), (50.0, 50.0, 20.0, -25.0, 600));
        let size = opened_size(&ctx).unwrap();
        assert!(size >= ctx.trader.fee_gate_sol() / 0.01, "size {size}");
    }

    #[tokio::test]
    async fn the_explorer_never_enters_a_hard_blocked_a_mayhem_or_a_quiet_coin() {
        // a coin Scam Shield blocked on a HARD rule
        let ctx = test_ctx(good_report(), false);
        let t = create();
        let t0 = busy_coin(&ctx, &t, 700);
        life_register(&ctx, &t, t0, ShieldVerdict::Blocked("MINT_AUTHORITY".into()), now_ms() + 60_000);
        run_book(&ctx, &t.mint).await;
        assert_eq!(lane_positions(&ctx, "explorer"), 0);
        // a coin whose curve is mayhem: try_enter's last line of defence
        let ctx = test_ctx(good_report(), false);
        let t = create();
        let t0 = seed_program_wide(&ctx, &t, 700, |s| {
            for i in 0..40 {
                s.trade(3.0 + i as f64 * 10.0, &format!("m{i:02}"), true, 0.4);
            }
            keep_alive(s, 420.0, 680.0);
        });
        ctx.trader.feed.store.add(Trade { mayhem: true, recv_ms: t0 + 5_000, slot: 5000, signature: "mayhem-1".into(), ..ctx.trader.feed.store.last(&t.mint).unwrap() });
        life_register(&ctx, &t, t0, ShieldVerdict::Passed(Box::new(lane_facts(&ctx, &t))), now_ms() + 60_000);
        run_book(&ctx, &t.mint).await;
        assert_eq!(lane_positions(&ctx, "explorer"), 0, "{:?}", lane_rows(&ctx, &t.mint, "explorer"));
        // a quiet coin: 3 trades in 12 minutes is under one a minute
        let ctx = test_ctx(good_report(), false);
        let t = create();
        let t0 = seed_program_wide(&ctx, &t, 700, |s| {
            s.trade(3.0, "q1", true, 0.4);
            s.trade(200.0, "q2", true, 0.4);
            s.trade(400.0, "q3", true, 0.4);
        });
        life_register(&ctx, &t, t0, ShieldVerdict::Soft("COPYCAT".into(), Box::new(lane_facts(&ctx, &t))), now_ms() + 60_000);
        run_book(&ctx, &t.mint).await;
        assert_eq!(lane_positions(&ctx, "explorer"), 0);
    }

    #[tokio::test]
    async fn the_explorer_never_goes_over_its_hourly_cap_and_its_lane_stops_nothing_else() {
        let ctx = test_ctx(good_report(), false);
        ctx.trader.learner.cur.save_settings(r#"{"capPerHour": 2}"#).unwrap();
        let t = create();
        for n in 0..5u32 {
            let tn = other_coin(&t, n);
            let t0 = busy_coin(&ctx, &tn, 700);
            life_register(&ctx, &tn, t0, ShieldVerdict::Soft("COMMUNITY".into(), Box::new(lane_facts(&ctx, &tn))), now_ms() + 60_000);
            run_book(&ctx, &tn.mint).await;
        }
        assert_eq!(lane_positions(&ctx, "explorer"), 2, "capped at 2 an hour");
        assert!(ctx.db.with_conn(|c| c.query_row("SELECT COUNT(*) FROM decisions WHERE reason='EXPLORER_CAP'", [], |r| r.get::<_, i64>(0)).unwrap()) >= 1);
    }

    #[tokio::test]
    async fn the_explorer_is_not_stopped_by_the_daily_trade_count_a_losing_streak_the_allocator_or_a_cold_market() {
        let ctx = test_ctx(good_report(), false);
        ctx.trader.learner.cur.save_settings(r#"{"capPerHour": 120}"#).unwrap();
        // 3 losses in a row would halt a normal lane for good, and 30 trades would stop it for the day
        let lane = ctx.trader.lane("explorer").unwrap();
        {
            let mut r = lane.risk.lock().unwrap();
            for i in 0..40 {
                r.record_open(1_000 + i, &format!("c{i}"), 0.1, 0.0);
                r.record_close(2_000 + i, &format!("c{i}"), 0.1, -0.02, true);
            }
            assert!(r.halt.is_none(), "no sticky halt for the learning lane");
        }
        let normal = ctx.trader.lane("momentum").unwrap();
        {
            let mut r = normal.risk.lock().unwrap();
            for i in 0..3 {
                r.record_open(1_000 + i, &format!("n{i}"), 0.1, 0.0);
                r.record_close(2_000 + i, &format!("n{i}"), 0.1, -0.02, true);
            }
            assert!(r.halt.is_some(), "a normal lane still halts after 3 losses");
        }
        // 40 losing closes would trip the auto-pause of any other lane (95% range of the mean fully below 0): not the explorer's
        ctx.db.with_conn(|c| {
            for i in 0..40 {
                let _ = c.execute("INSERT INTO positions(lane,mint,symbol,state,kind,entry_ms,exit_ms,size_sol,pnl_sol,pnl_pct) VALUES('explorer',?,'S','CLOSED','trade',?,?,0.1,-0.02,-20)", rusqlite::params![format!("L{i}"), 1_000 + i, 2_000 + i]);
                let _ = c.execute("INSERT INTO positions(lane,mint,symbol,state,kind,entry_ms,exit_ms,size_sol,pnl_sol,pnl_pct) VALUES('quick-scalp',?,'S','CLOSED','trade',?,?,0.1,-0.02,-20)", rusqlite::params![format!("Q{i}"), 1_000 + i, 2_000 + i]);
            }
        });
        let paused = ctx.trader.auto_pause_check();
        assert!(paused.iter().any(|l| l == "quick-scalp"), "a normal lane with 40 losses is paused: {paused:?}");
        assert!(ctx.trader.lane_pause_note("explorer").is_none() && !paused.iter().any(|l| l == "explorer"), "the explorer is never auto-paused");
        ctx.trader.set_market_mode(&crate::market_mode::Reading { mode: crate::market_mode::Mode::Cold, points: -5.0, factors: vec![] }, now_ms());
        assert!(!ctx.trader.mode_pauses("explorer"));
        assert!(!ctx.trader.alloc_applies("explorer"), "the allocator never sizes or pauses the explorer");
        let t = create();
        let t0 = busy_coin(&ctx, &t, 700);
        life_register(&ctx, &t, t0, ShieldVerdict::Soft("COMMUNITY".into(), Box::new(lane_facts(&ctx, &t))), now_ms() + 60_000);
        run_book(&ctx, &t.mint).await;
        assert_eq!(lane_positions(&ctx, "explorer"), 41, "the 40 rows added above plus the new entry: {:?}", lane_rows(&ctx, &t.mint, "explorer"));
        // Cold does not halve its size: it would fall under the fee gate
        let size: f64 = ctx.db.with_conn(|c| c.query_row("SELECT size_sol FROM positions WHERE lane='explorer' AND mint=?", [&t.mint], |r| r.get(0)).unwrap());
        assert!(size >= ctx.trader.fee_gate_sol() / 0.01);
    }

    #[tokio::test]
    async fn every_lane_stores_the_same_cheap_curve_flow_and_buyer_numbers_so_the_learned_filter_sees_a_complete_vector() {
        let ctx = test_ctx(good_report(), false);
        let t = create();
        let t0 = busy_coin(&ctx, &t, 700);
        // a lane that fills in no extras of its own (as the momentum path does): try_enter completes the vector from the lifecycle
        let pick = Pick { mint: t.mint.clone(), symbol: t.symbol.clone(), creator: t.trader_public_key.clone(), curve_key: t.bonding_curve_key.clone(), score: 70.0, features: EntryFeatures { score: 70.0, buyers: 12, buys: 30, sells: 5, ratio: 6.0, curve_sol: 8.0, age_seconds: 60.0, mcap_sol: 40.0, picked_ms: t0, ..Default::default() }, size_factor: 1.0 };
        assert!(ctx.trader.try_enter("momentum", &pick).await.is_ok());
        let json: String = ctx.db.with_conn(|c| c.query_row("SELECT json FROM trade_features WHERE lane='momentum'", [], |r| r.get(0)).unwrap());
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert!(v["extra"]["tradesPerMin"].as_f64().unwrap() > 1.0, "{json}");
        assert!(v["extra"]["progressPct"].as_f64().unwrap() > 0.0 && v["extra"]["buyersLife"].as_u64().unwrap() > 5, "{json}");
        let x: Vec<u8> = ctx.db.with_conn(|c| c.query_row("SELECT x FROM lm_samples WHERE lane='momentum'", [], |r| r.get(0)).unwrap());
        assert_eq!(x.len(), crate::curriculum::NF * 4, "the vector was stored");
    }

    #[tokio::test]
    async fn learning_mode_is_off_in_live_mode_and_when_switched_off() {
        let ctx = test_ctx(good_report(), false);
        assert!(ctx.trader.lane_enabled("explorer"));
        ctx.trader.learner.cur.set_enabled(false, 1);
        assert!(!ctx.trader.lane_enabled("explorer"));
        let t = create();
        let t0 = busy_coin(&ctx, &t, 700);
        life_register(&ctx, &t, t0, ShieldVerdict::Soft("COMMUNITY".into(), Box::new(lane_facts(&ctx, &t))), now_ms() + 60_000);
        run_book(&ctx, &t.mint).await;
        assert_eq!(lane_positions(&ctx, "explorer"), 0);
        // live mode: the dial is 1.0 whatever the switch says
        let mut cfg = Config::from_json(include_str!("../../config.json")).unwrap();
        cfg.mode = crate::config::Mode::Live;
        let db = Arc::new(Db::open(":memory:").unwrap());
        let cur = crate::curriculum::Curriculum::new(db, &cfg);
        assert!(!cur.active());
        assert_eq!(cur.strictness(), 1.0);
        let mut t = crate::learning::lane_baseline(&cfg, "momentum");
        let before = t.cfg.observation.min_score;
        cur.overlay(&cfg, "momentum", &mut t);
        assert_eq!(t.cfg.observation.min_score, before);
    }

    #[tokio::test]
    async fn a_coin_scam_shield_blocked_or_has_not_judged_yet_is_never_entered_by_the_lifecycle_book() {
        let ctx = test_ctx(good_report(), false);
        let t = create();
        let t0 = seed_program_wide(&ctx, &t, 140, |s| second_wave_market(s, 6));
        life_register(&ctx, &t, t0, ShieldVerdict::Blocked("MINT_AUTH".into()), now_ms() + 60_000);
        run_book(&ctx, &t.mint).await;
        assert_eq!(lane_positions(&ctx, "second-wave"), 0);
        assert_eq!(life_count(&ctx), 0, "a blocked coin leaves the book at once");
        assert!(ctx.trader.feed.store.life(&t.mint).is_some(), "its state stays for the recorder and the counts");
        // still being checked: the lane waits, enters nothing, and keeps the coin
        let ctx = test_ctx(good_report(), false);
        let t = create();
        let t0 = seed_program_wide(&ctx, &t, 140, |s| second_wave_market(s, 6));
        life_register(&ctx, &t, t0, ShieldVerdict::Pending, now_ms() + 60_000);
        assert!(life_tick(&ctx, &t.mint, now_ms()).await);
        assert_eq!(lane_positions(&ctx, "second-wave"), 0);
        // the verdict arrives (cached once): now the lane enters on the next tick
        life_set_verdict(&ctx, &t.mint, ShieldVerdict::Passed(Box::new(lane_facts(&ctx, &t))));
        ctx.life.lock().unwrap().get_mut(&t.mint).unwrap().seen_version = u64::MAX;
        run_book(&ctx, &t.mint).await;
        assert_eq!(lane_positions(&ctx, "second-wave"), 1, "{:?}", lane_rows(&ctx, &t.mint, "second-wave"));
    }

    #[tokio::test]
    async fn the_score_row_lists_the_five_parts_and_every_scored_coin_gets_the_lane_features() {
        let ctx = test_ctx(good_report(), false);
        let t = create();
        seed_busy_coin(&ctx, &t);
        let facts = clean_facts(&ctx, &t);
        observe_and_trade(ctx.clone(), t.clone(), now_ms() - 61_000, facts).await;
        let obs = decisions_of(&ctx, &t.mint, "observation");
        assert!(obs[0].2.contains("Parts: buy/sell ratio") && obs[0].2.contains("wallets") && obs[0].2.contains("Wallets 16"), "{}", obs[0].2);
        let f = decisions_of(&ctx, &t.mint, "lane-features");
        assert_eq!(f.len(), 1, "one features row per scored coin");
        let j: serde_json::Value = serde_json::from_str(&f[0].2).unwrap();
        for k in ["peakMultiple", "givebackPct", "netFlow30sSol", "priceVsHighPct", "highWindowTrades", "tradersSoFar", "block0Wallets", "smartWallets"] {
            assert!(j.get(k).is_some(), "{k} missing in {j}");
        }
        assert!(j["smartWallets"].is_null(), "no wallet list exists, so nothing is claimed");
        // these rows are not Scam Shield checks and do not change today's counts
        let (checked, ..) = ctx.db.summary(0);
        let with_rows = ctx.db.with_conn(|c| c.query_row("SELECT COUNT(DISTINCT mint) FROM decisions WHERE stage NOT IN ('observation','x-monitor','sprint','funder') AND stage NOT LIKE 'lane%'", [], |r| r.get::<_, i64>(0)).unwrap()) as u32;
        assert_eq!(checked, with_rows);
    }

    #[test]
    fn no_lane_can_trade_live_there_is_one_paper_executor_and_no_signing_code_in_the_new_files() {
        // even a config that says "live" gets the paper executor: there is no live executor in this build
        let mut cfg = Config::from_json(include_str!("../../config.json")).unwrap();
        cfg.mode = crate::config::Mode::Live;
        let db = Arc::new(Db::open(":memory:").unwrap());
        let t = Trader::new(cfg.clone(), db, Hub::new(), TradeFeed::offline(), None, 150.0, std::env::temp_dir(), true);
        assert_eq!(t.exec.name(), "paper");
        for l in ["momentum", "dip-40pct", "deep-sprint", "grad-confirm", "early-crowd", "breakout", "second-wave", "sweep-reclaim", "bos-fvg", "proof-momentum", "dip-reclaim", "attention-early", "attention-early-clean", "quick-scalp", "setuh-dip", "monty-dip-entry", "monty-dip-entry-3x", "meta-beta", "meta-runner-dip", "x-thesis", "setuh-preset-momentum", "tjr-preset-momentum"] {
            assert!(t.lane(l).is_some(), "{l}");
        }
        // the new lanes never reach a live path: no `live` module exists, and the files the lanes live in hold none of the gate's patterns
        assert!(!std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/src/live")).exists());
        for f in ["strategies.rs", "setups.rs", "lab.rs", "leaderboard.rs"] {
            let src = std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src").join(f)).unwrap();
            // the patterns are built from pieces so this test file does not itself trip the live gate script
            for (a, b) in [("send", "Transaction"), ("send", "_transaction"), ("sendRaw", "Transaction"), ("Key", "pair"), ("trade", "-local"), ("sign", "Transaction"), ("sign", "_transaction")] {
                let pat = format!("{a}{b}");
                assert!(!src.contains(&pat), "{f} must not hold {pat}");
            }
        }
    }

    #[test]
    fn opts_default_to_public_rpc_without_keys() {
        let cfg = Config::from_json(include_str!("../../config.json")).unwrap();
        let _g = crate::secrets::TEST_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        std::env::remove_var("CT_RPC_URL");
        std::env::remove_var("HELIUS_API_KEY");
        let o = EngineOpts::new(cfg, ":memory:");
        assert_eq!(o.rpc_url, crate::rpc::PUBLIC_RPC);
        assert!(!o.relax_egress);
    }

    // ------------------------------------------------------------------ followed X accounts (SPEC 4e-2), with a fake X runner

    /// The fake X runner: the extension is ready, the app queues the next read of a followed account, and the "page" answers with `posts`.
    fn fake_x_read(ctx: &Ctx, handle: &str, posts: Vec<crate::xmon::model::XTweet>, now: i64) -> bool {
        use crate::xmon::{model::*, ExtStatus};
        ctx.xmon.set_ext_status(ExtStatus { logged_in: Some(true), ..Default::default() }, now);
        ctx.xmon.tick(now); // queues the read when one is due
        let Some(j) = ctx.xmon.next_job(now) else { return false };
        assert!(j.follow && j.kind == "profile" && j.key == handle, "{j:?}");
        let user = XUser { rest_id: format!("rest-{handle}"), screen_name: handle.into(), name: handle.into(), created_at_ms: now - 400 * 86_400_000, followers: 90_000, ..Default::default() };
        ctx.xmon.submit(XResult { job_id: j.id, kind: "profile".into(), key: handle.into(), ok: true, state: "ok".into(), user: Some(user), posts, ..Default::default() }, now).unwrap();
        true
    }

    fn tweet(id: &str, text: &str, ms: i64, who: &str) -> crate::xmon::model::XTweet {
        crate::xmon::model::XTweet { id: id.into(), text: text.into(), created_at_ms: ms, author: Some(crate::xmon::model::XUser { screen_name: who.into(), ..Default::default() }), ..Default::default() }
    }

    /// A coin 240 s old that the lifecycle book follows: a few early buyers (no spike), a quiet minute after the post.
    fn thesis_coin(ctx: &Arc<Ctx>, t: &FeedMsg, spike_before_post: bool) -> i64 {
        let t0 = seed_program_wide(ctx, t, 240, |s| {
            for i in 0..4 {
                s.trade(5.0 + i as f64 * 8.0, &format!("e{i:02}"), true, if spike_before_post { 2.5 } else { 0.8 });
            }
            keep_alive(s, 40.0, 120.0);
            // after the post (at 130 s): small buys, the price drifts up a little
            for i in 0..3 {
                s.trade(140.0 + i as f64 * 20.0, &format!("f{i:02}"), true, 0.3);
            }
        });
        life_register(ctx, t, t0, ShieldVerdict::Passed(Box::new(lane_facts(ctx, t))), now_ms() + 600_000);
        t0
    }

    #[tokio::test]
    async fn a_followed_accounts_post_becomes_a_signal_a_bounded_boost_a_paper_trade_and_a_judged_record() {
        let ctx = test_ctx(good_report(), false);
        let t = create();
        let t0 = thesis_coin(&ctx, &t, false);
        let f = &ctx.xmon.follow;
        f.add("@KolAcct", "user", now_ms()).unwrap();
        let post_ms = t0 + 130_000;
        let url = "https://x.com/kolacct/status/9001";
        assert!(fake_x_read(&ctx, "kolacct", vec![tweet("9001", &format!("${} is early, the thesis is simple", t.symbol), post_ms, "kolacct")], now_ms()));
        thesis_glue::thesis_tick(&ctx, now_ms());
        let sigs = f.signals(10);
        assert_eq!(sigs.len(), 1, "{sigs:?}");
        let s = &sigs[0];
        assert_eq!((s.handle.as_str(), s.kind.as_str(), s.mint.as_str(), s.state.as_str(), s.skip_reason.as_str()), ("kolacct", "ticker", t.mint.as_str(), "open", ""));
        assert_eq!(s.post_url, url, "the signal links the exact post");
        assert!(s.post_text.contains("is early") && s.points == 3.0 && s.price0 > 0.0);
        // the bounded boost for the coin, never above 6 whatever the accounts add up to
        let k = ctx.thesis.for_mint(&t.mint, 6.0).expect("the coin has a live signal");
        assert_eq!((k.points, k.handle.as_str()), (3.0, "kolacct"));
        assert_eq!(ctx.thesis.for_mint(&t.mint, 2.0).unwrap().points, 2.0);
        assert!(ctx.hub.snapshot().iter().any(|e| matches!(e, EngineEvent::Activity { text, .. } if text.contains("Thesis signal") && text.contains(url))));
        // journal and decisions carry it
        assert!(decisions_of(&ctx, &t.mint, "thesis-signal").iter().any(|d| d.0 == "pass" && d.2.contains(url)));
        // the x-thesis paper lane buys it (named 110 s ago, price moved little since), every other check still ran
        run_book(&ctx, &t.mint).await;
        assert_eq!(lane_positions(&ctx, "x-thesis"), 1, "{:?}", lane_rows(&ctx, &t.mint, "x-thesis"));
        let sig = f.signal(s.id).unwrap();
        assert!(sig.trade_id > 0, "the paper trade is linked to the post");
        let feats = ctx.trader.learner.features_of(sig.trade_id).expect("features saved with the trade");
        assert_eq!((feats.thesis_account.as_str(), feats.thesis_boost, feats.thesis_post.as_str()), ("kolacct", 3.0, url));
        // the other lanes saw the boost as a buyer-bar relief of 3 percent (logged on the entry), and the signal came from a followed account only
        assert!(f.stats("kolacct").judged == 0);
        // 31 minutes after the post the signal is judged on the coin's own trades
        thesis_glue::thesis_tick(&ctx, post_ms + 31 * 60_000);
        let j = f.signal(s.id).unwrap();
        assert!(matches!(j.state.as_str(), "judged" | "unknown"), "{j:?}");
        if j.state == "judged" {
            assert!(["hit", "miss", "flat"].contains(&j.outcome.as_str()));
            assert_eq!(f.stats("kolacct").judged, 1);
        }
        assert!(ctx.thesis.for_mint(&t.mint, 6.0).is_none(), "an old signal gives no boost");
    }

    #[tokio::test]
    async fn the_exit_liquidity_guard_skips_a_coin_that_already_ran_or_that_a_big_holder_sold_and_logs_it() {
        let ctx = test_ctx(good_report(), false);
        let t = create();
        let t0 = thesis_coin(&ctx, &t, true); // 4 buys of 2.5 SOL before the post: the coin is far up
        ctx.xmon.follow.add("kolacct", "user", now_ms()).unwrap();
        assert!(fake_x_read(&ctx, "kolacct", vec![tweet("1", &format!("${} gm", t.symbol), t0 + 130_000, "kolacct")], now_ms()));
        thesis_glue::thesis_tick(&ctx, now_ms());
        let s = &ctx.xmon.follow.signals(5)[0];
        assert!(s.skip_reason.contains("exit liquidity") && s.skip_reason.contains("rose"), "{s:?}");
        assert_eq!(s.points, 0.0);
        assert!(ctx.thesis.for_mint(&t.mint, 6.0).is_none(), "a skipped signal gives no boost");
        run_book(&ctx, &t.mint).await;
        assert_eq!(lane_positions(&ctx, "x-thesis"), 0);
        let d = decisions_of(&ctx, &t.mint, "thesis-signal");
        assert!(d.iter().any(|x| x.0 == "block" && x.1 == "THESIS_EXIT_LIQUIDITY"), "{d:?}");
        // it is still tracked for the account's record
        assert_eq!(ctx.xmon.follow.signals_in_state("open").len(), 1);
    }

    #[tokio::test]
    async fn an_ambiguous_ticker_an_unknown_address_and_a_muted_account_make_no_trade_signal() {
        let ctx = test_ctx(good_report(), false);
        let t = create();
        let _ = thesis_coin(&ctx, &t, false);
        let mut t2 = create();
        t2.mint = "9zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz".into(); // another live coin with the same ticker
        life_register(&ctx, &t2, now_ms() - 100_000, ShieldVerdict::Pending, now_ms() + 600_000);
        let f = &ctx.xmon.follow;
        f.add("kolacct", "user", now_ms()).unwrap();
        f.add("quietone", "user", now_ms()).unwrap();
        let now = now_ms();
        assert!(fake_x_read(&ctx, "kolacct", vec![tweet("1", &format!("${} and CA 7GCihgDB8fe6KNjn2MYtkzZcRjQy3t9GHdC8uHYmW2hr", t.symbol), now - 60_000, "kolacct")], now));
        thesis_glue::thesis_tick(&ctx, now);
        let sigs = f.signals(10);
        assert_eq!(sigs.len(), 2, "{sigs:?}");
        assert!(sigs.iter().all(|s| s.state == "untracked"), "{sigs:?}");
        assert!(sigs.iter().any(|s| s.skip_reason.contains("matches 2 live coins")));
        assert!(sigs.iter().any(|s| s.skip_reason.contains("not one our feed follows")));
        assert!(ctx.thesis.for_mint(&t.mint, 6.0).is_none());
        // a muted account is not read and makes nothing
        f.set_muted("quietone", true, false, "", now);
        let before = f.signals(50).len();
        assert!(f.next_due(now + 11 * 60_000).as_deref() != Some("quietone"));
        f.ingest("quietone", &[tweet("5", &format!("${}", t.symbol), now - 1000, "quietone")], now);
        thesis_glue::thesis_tick(&ctx, now + 1);
        assert_eq!(f.signals(50).len(), before, "a muted account's post makes no signal");
    }

    #[tokio::test]
    async fn several_accounts_on_one_coin_add_up_but_never_above_six_points() {
        let ctx = test_ctx(good_report(), false);
        let t = create();
        let t0 = thesis_coin(&ctx, &t, false);
        let f = &ctx.xmon.follow;
        for (i, h) in ["acct_a", "acct_b", "acct_c"].iter().enumerate() {
            f.add(h, "user", now_ms()).unwrap();
            f.ingest(h, &[tweet(&format!("p{i}"), &format!("${}", t.symbol), t0 + 130_000 + i as i64, h)], now_ms());
        }
        thesis_glue::thesis_tick(&ctx, now_ms());
        assert_eq!(f.signals_in_state("open").len(), 3);
        assert_eq!(ctx.thesis.for_mint(&t.mint, ctx.cfg.x_monitor.follow.boost_max).unwrap().points, 6.0, "3 + 3 + 3 is held at the cap of 6");
        let sc = crate::picker::with_boosts(crate::picker::Scored { score: 70.0, parts: vec![], gates: vec![], picked: false }, 0.0, 99.0, &crate::xmon::score::XEval::empty(crate::xmon::score::XStatus::Off, "test"), 80.0);
        assert!(sc.score <= 76.01, "the picker holds the thesis points to 6: {}", sc.score);
    }
}
