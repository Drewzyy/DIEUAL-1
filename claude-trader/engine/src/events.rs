use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "kebab-case")]
pub enum AgentId {
    ClaudeBot,
    ScamShield,
    TokenPicker,
    Executor,
    HoldTimer,
    ThesisFinder,
    MemecoinMonitor,
    XMonitor,
    TopTraderMonitor,
    TopGainers,
}

impl AgentId {
    pub const AGENTS: [AgentId; 9] = [
        AgentId::ScamShield,
        AgentId::TokenPicker,
        AgentId::Executor,
        AgentId::HoldTimer,
        AgentId::ThesisFinder,
        AgentId::MemecoinMonitor,
        AgentId::XMonitor,
        AgentId::TopTraderMonitor,
        AgentId::TopGainers,
    ];
}

/// green = working, amber = waiting, grey = idle, red = blocked
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum StatusColor {
    Green,
    Amber,
    Grey,
    Red,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AgentStatus {
    pub agent: AgentId,
    pub color: StatusColor,
    pub line: String,
}

/// Everything the engine tells the UI. Sent over the Tauri event "engine-event".
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum EngineEvent {
    Status(AgentStatus),
    /// A message moved between two nodes: the line pulses green.
    #[serde(rename_all = "camelCase")]
    Pulse { from: AgentId, to: AgentId, text: String },
    #[serde(rename_all = "camelCase")]
    Activity { ts: i64, agent: AgentId, text: String, mint: Option<String>, #[serde(default)] source_url: Option<String> },
    #[serde(rename_all = "camelCase")]
    Decision { ts: i64, agent: AgentId, text: String },
    /// A new token was seen on the live feed (Watchlist row is created).
    #[serde(rename_all = "camelCase")]
    Token { ts: i64, mint: String, symbol: String, name: String, creator: String, mcap_sol: f64 },
    /// Outcome of one Scam Shield stage for one token. Every pass and every block is one of these.
    #[serde(rename_all = "camelCase")]
    Verdict {
        ts: i64,
        mint: String,
        symbol: String,
        stage: String,
        /// "pass" or "block"
        outcome: String,
        /// Machine code such as MINT_AUTHORITY (empty for a plain pass).
        reason: String,
        /// Plain-language explanation.
        detail: String,
        /// LOW_SIGNAL, ELEVATED or HIGH (exit-liquidity risk).
        verdict: String,
        evidence: Vec<Evidence>,
    },
    /// Token Picker observation result.
    #[serde(rename_all = "camelCase")]
    Score {
        ts: i64,
        mint: String,
        symbol: String,
        score: f64,
        min_score: f64,
        picked: bool,
        buyers: u32,
        buys: u32,
        sells: u32,
        ratio: f64,
        price_change_pct: f64,
        curve_sol: f64,
        mcap_sol: f64,
        gates: Vec<String>,
    },
    /// Today's Scam Shield totals (from the decisions table).
    #[serde(rename_all = "camelCase")]
    ShieldSummary { ts: i64, checked: u32, blocked: u32, passed: u32, by_reason: Vec<ReasonCount> },
    /// Open positions plus the few most recently closed ones (for the chart), refreshed about once a second.
    #[serde(rename_all = "camelCase")]
    Positions { ts: i64, positions: Vec<PositionView> },
    /// Paper account, performance, fees and equity curve per entry style (first lane is the main one).
    /// The top-bar totals add up every paper lane except the shadow test lane.
    #[serde(rename_all = "camelCase")]
    Stats {
        ts: i64,
        balance_sol: f64,
        bankroll_sol: f64,
        sol_usd: f64,
        replay: bool,
        #[serde(default)]
        total_pnl_today_sol: f64,
        #[serde(default)]
        total_pnl_sol: f64,
        #[serde(default)]
        trades_today_all: u32,
        #[serde(default)]
        open_all: u32,
        #[serde(default)]
        buys_today_all: u32,
        #[serde(default)]
        sells_today_all: u32,
        #[serde(default)]
        unrealized_sol: f64,
        lanes: Vec<LaneStats>,
    },
    /// Kill switch state, refreshed about once a second.
    #[serde(rename_all = "camelCase")]
    Kill(KillState),
    /// The learning journal: latest entries, changes, next review, efficiency notes.
    Learning(Box<crate::learning::LearningSnapshot>),
    /// Learning mode (paper curriculum): the "Learning stage" card.
    Curriculum(Box<crate::curriculum::CurriculumView>),
    /// The Strategy Lab: progress and result of a replay of the recorded feed through every lane (SPEC 6d).
    Lab(Box<crate::lab::LabView>),
    /// Live paper results of every lane side by side, with the lane switches and auto-pause notes (SPEC 6d). About every 10 s.
    Lanes(Box<crate::lab::LanesView>),
    /// Paper trades per day per lane, why lanes did not trade, the exploration budget and the soft daily goal (SPEC 6h). About every 30 s.
    Flow(Box<crate::flow::FlowView>),
    /// Deployer reputation, launch metadata boost, block-0 fee impact and the post-grad-boost lane (SPEC 6g). About every 30 s.
    Insights(Box<crate::insights::InsightsView>),
    /// Checks the current executor cannot run (shown as "skipped in paper"). Sent once at start.
    #[serde(rename_all = "camelCase")]
    Skipped { executor: String, checks: Vec<crate::exec::SkippedCheck> },
    /// Where to read about a coin: its own website, X and Telegram from its metadata. Empty strings when it has none.
    #[serde(rename_all = "camelCase")]
    Links { mint: String, website: String, twitter: String, telegram: String },
    /// Is market data reaching the Token Picker? Sent about every 2 s.
    FeedHealth(FeedHealthView),
    /// Where coins dropped off today, from real counts ("Why no trades" card). Sent about every 2 s.
    Funnel(FunnelView),
    /// Chrome extension link: is one paired, is one connected right now. Never carries the pairing code or token.
    #[serde(rename_all = "camelCase")]
    Extension {
        ts: i64,
        paired: bool,
        connected: bool,
        last_seen_ms: i64,
        /// Version the extension reported (last known, also while it is offline). Empty before the first report.
        #[serde(default)]
        version: String,
        /// Version of the extension files in the stable folder (what a reload gives).
        #[serde(default)]
        disk_version: String,
        /// This app's own version.
        #[serde(default)]
        app_version: String,
        /// Last time the extension said anything (ms). 0 = never since the app started.
        #[serde(default)]
        heartbeat_ms: i64,
        /// "ok", "reloading" (the app asked it to reload), or "manual" (it must be loaded from the stable folder once).
        #[serde(default)]
        link: String,
        /// Set for a while after the extension came back with a newer version.
        #[serde(default)]
        updated_to: String,
        #[serde(default)]
        updated_at: i64,
        /// The pages the bot needs, as the extension last saw them.
        #[serde(default)]
        pages: Vec<PageStatus>,
        #[serde(default)]
        pages_ts: i64,
    },
    /// X Monitor and Thesis Finder: status, rising accounts, latest checks, stories and narratives. Sent about every 2 s.
    XMonitor(Box<crate::xmon::XMonitorView>),
    /// The market conditions risk dial and the active metas (SPEC 6e). Sent about every 10 s and when the mode changes.
    Market(Box<crate::market_mode::MarketView>),
    /// The stock venue (paper only): balances, lanes, positions, watchlist and news. Sent about every 2 s while Stocks is on.
    Stocks(Box<crate::stocks::view::StocksView>),
}

/// One line of the "pages the bot needs" checklist, reported by the extension. Display data only.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct PageStatus {
    pub id: String,
    pub label: String,
    /// "open", "missing", "loggedout", "off" (the person switched that page off) or "standby" (optional, opens when needed).
    pub state: String,
    pub url: String,
}

impl PageStatus {
    /// Keep only plain, short, known values (the extension is trusted to paint a list, not to inject anything).
    pub fn clean(&self) -> Option<PageStatus> {
        let ok_id = !self.id.is_empty() && self.id.len() <= 40 && self.id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
        let ok_state = matches!(self.state.as_str(), "open" | "missing" | "loggedout" | "off" | "standby");
        if !ok_id || !ok_state {
            return None;
        }
        let cut = |s: &str, n: usize| s.chars().filter(|c| !c.is_control()).take(n).collect::<String>();
        let url = if self.url.starts_with("https://") { cut(&self.url, 200) } else { String::new() };
        Some(PageStatus { id: self.id.clone(), label: cut(&self.label, 60), state: self.state.clone(), url })
    }
}

/// Health of the buy/sell data (the trade feed). Plain numbers for the Memecoin Monitor node and Settings > Connections.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct FeedHealthView {
    pub ts: i64,
    /// New-coin feed (PumpPortal) connected.
    pub coins_connected: bool,
    /// Trade feed (RPC WebSocket) connected.
    pub trades_connected: bool,
    /// Coins we are collecting trades for right now.
    pub watched: u32,
    /// Subscriptions the node confirmed.
    pub subs_active: u32,
    pub trades_last_min: u32,
    pub trades_total: u64,
    /// ms epoch of the newest decoded trade, 0 if none yet.
    pub last_trade_ms: i64,
    /// Last problem the node reported (key masked). Empty if none.
    pub last_error: String,
    /// Plain-language warning. Empty when all is well.
    pub warn: String,
    /// RugCheck requests made and failed so far (it is free and often busy).
    pub rug_requests: u64,
    pub rug_failures: u64,
    /// "Watch all pump.fun trades" is on (one program-wide subscription).
    #[serde(default)]
    pub all_trades: bool,
    /// Coins with live rolling state in the trade store (every coin seen in program-wide mode).
    #[serde(default)]
    pub coins_tracked: u32,
    /// Coins in the strategy lanes' lifecycle book.
    #[serde(default)]
    pub lifecycle_coins: u32,
    /// Data received per day at the current rate (MB) and its Helius cost in credits per day.
    #[serde(default)]
    pub mb_per_day: f64,
    #[serde(default)]
    pub credits_per_day: f64,
}

/// Counts for the "Why no trades" card (today, UTC day).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct FunnelView {
    pub ts: i64,
    pub seen: u32,
    pub blocked: u32,
    pub blocked_reasons: Vec<ReasonCount>,
    /// Passed Scam Shield and still being checked or watched.
    pub in_progress: u32,
    pub scored: u32,
    /// Scored coins for which not one buy or sell was seen.
    pub scored_no_trades: u32,
    pub best_score: f64,
    pub best_symbol: String,
    pub min_score: f64,
    /// Gates that stopped the 10 best-scoring coins that were not picked.
    pub best_blocked_by: Vec<ReasonCount>,
    pub picked: u32,
    pub bought: u32,
    /// Coins judged on our own on-chain checks because RugCheck gave no answer: passed, blocked.
    pub rug_fallback_passed: u32,
    pub rug_fallback_blocked: u32,
    /// Coins whose buys and sells reach the app right now (every pump.fun coin when "Watch all pump.fun trades" is on).
    #[serde(default)]
    pub feed_coins: u32,
    /// Coins the strategy lanes are following over their life right now.
    #[serde(default)]
    pub lanes_following: u32,
    #[serde(default)]
    pub all_trades: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct KillState {
    pub ts: i64,
    /// True while the kill switch is on (persisted in SQLite, survives a restart).
    pub killed: bool,
    pub killed_at_ms: i64,
    /// Positions still being sold, and positions already closed by the kill switch.
    pub closing: u32,
    pub closed: u32,
    pub items: Vec<KillItem>,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct KillItem {
    pub symbol: String,
    pub lane: String,
    pub status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ExitMark {
    pub ts: i64,
    pub price: f64,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PositionView {
    pub id: i64,
    pub lane: String,
    pub mint: String,
    pub symbol: String,
    /// OPEN, SELLING or CLOSED
    pub state: String,
    pub entry_ts: i64,
    pub entry_price: f64,
    pub current_price: f64,
    pub size_sol: f64,
    pub tokens_remaining: f64,
    /// Net P/L in SOL after every fee, marked at what the remaining tokens would really fetch (never mid price).
    pub pnl_sol: f64,
    pub pnl_pct: f64,
    /// Price move against the entry price (what the stops and targets read).
    pub price_pct: f64,
    pub hold_seconds: f64,
    pub next_action: String,
    pub soft_stop: f64,
    pub hard_stop: f64,
    pub take_profits: Vec<f64>,
    pub tranches_done: u32,
    pub exits: Vec<ExitMark>,
    pub exit_reason: String,
    /// Recent curve trades as [ms, price] for the candles.
    pub ticks: Vec<[f64; 2]>,
    /// True when the market data is a scripted replay, not the live feed.
    pub replay: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LaneStats {
    pub lane: String,
    pub trades: u32,
    pub wins: u32,
    pub losses: u32,
    pub win_rate_pct: f64,
    pub avg_win_sol: f64,
    pub avg_loss_sol: f64,
    pub profit_factor: Option<f64>,
    pub max_drawdown_sol: f64,
    pub total_pnl_sol: f64,
    pub best_sol: f64,
    pub worst_sol: f64,
    pub trades_per_day: f64,
    /// [exit ms, equity SOL] after each closed trade. Empty with `equity_same` set when it did not change since the last event sent.
    pub equity: Vec<[f64; 2]>,
    #[serde(default)]
    pub equity_same: bool,
    pub fees_today: crate::curve::FeeBreakdown,
    pub fees_all: crate::curve::FeeBreakdown,
    /// Token-account rent out of the wallet for open positions (returned when each account closes).
    pub rent_locked_sol: f64,
    pub fee_per_trade: f64,
    pub pnl_today: f64,
    pub trades_today: u32,
    pub buys_today: u32,
    pub sells_today: u32,
    pub failed_buys: u32,
    pub open: u32,
    pub halted: Option<String>,
    pub paused: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Evidence {
    pub label: String,
    pub url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ReasonCount {
    pub reason: String,
    pub count: u32,
}
