use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Config {
    pub mode: Mode,
    pub paper: Paper,
    pub feed: Feed,
    pub filters: Filters,
    pub observation: Observation,
    pub entry: Entry,
    pub exits: Exits,
    pub fees: Fees,
    pub paper_fill: PaperFill,
    pub risk: Risk,
    pub learning: Learning,
    /// X Monitor and Thesis Finder (SPEC 4e). The weights are starting guesses, not measured values.
    #[serde(default)]
    pub x_monitor: XMonitor,
    /// Raw feed recorder (SPEC 4f): every decoded trade and launch, kept as compressed daily files for offline replay.
    #[serde(default)]
    pub recorder: RecorderCfg,
    /// Paper-only deep-curve sprint lane (SPEC 6c). The numbers come from one tiny unreplicated backtest: unverified.
    #[serde(default)]
    pub sprint: Sprint,
    /// The extra paper-only strategy lanes (SPEC 6d) and the Strategy Lab. Evidence is thin for every one of them: they exist to be measured.
    #[serde(default)]
    pub strategies: Strategies,
    /// The market conditions risk dial (SPEC 6e): Hot, Normal or Cold every 10 minutes from the SOL price, the trench and our own lanes.
    #[serde(default)]
    pub market_mode: MarketModeCfg,
    /// Selling in pieces when one sell would move the curve price (SPEC 6e).
    #[serde(default)]
    pub slicing: SliceCfg,
    /// Launch metadata score boost: Telegram link, number of social links, initial market cap (SPEC 6g). A bounded boost, never a lane.
    #[serde(default)]
    pub launch_boost: LaunchBoostCfg,
    /// Deployer reputation table and the serial-launch screen (SPEC 6g), built from our own create and migration events.
    #[serde(default)]
    pub deployers: DeployerCfg,
    /// Block-0 fee impact measurement (SPEC 6g). Measurement only: nothing trades on it.
    #[serde(default)]
    pub block0: Block0Cfg,
    /// The paper lane for the window right after a coin graduates to PumpSwap (SPEC 6g). Off by default.
    #[serde(default)]
    pub post_grad_boost: PostGradBoost,
    /// Learning mode (paper curriculum): an explorer lane that takes many small paper trades, a strictness dial for the other lanes,
    /// and an online model that learns from every closed trade. Paper only: it never runs in live mode.
    #[serde(default)]
    pub learning_mode: LearningModeCfg,
    /// The stock paper venue (paper only). Today only the focus list: which symbols it trades.
    #[serde(default)]
    pub stocks: StocksCfg,
}

/// Stock paper venue settings that ship in config.json.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct StocksCfg {
    pub focus: StockFocus,
}

/// How strictly the stock paper venue sticks to its focus symbols.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub enum FocusMode {
    /// Trade only the focus symbols (and finish anything already held).
    #[default]
    Focus,
    /// Focus symbols get priority and full size; other core names and gappers are still watched and traded at reduced size.
    FocusPlus,
    /// The earlier behavior: 20 core names plus gappers, all at full size.
    Wide,
}

/// The stock focus: the symbols the paper venue mainly trades. Starting choice: the two big US index ETFs.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct StockFocus {
    pub symbols: Vec<String>,
    pub mode: FocusMode,
    /// Size multiplier for non-focus names in focusPlus mode (0.5 = half the normal position).
    pub other_size_mult: f64,
}

impl Default for StockFocus {
    fn default() -> Self {
        StockFocus { symbols: vec!["SPY".into(), "QQQ".into()], mode: FocusMode::Focus, other_size_mult: 0.5 }
    }
}

impl StockFocus {
    pub fn is_focus(&self, sym: &str) -> bool {
        self.symbols.iter().any(|s| s.eq_ignore_ascii_case(sym))
    }
    /// Whether a new entry may be opened on this symbol.
    pub fn allows(&self, sym: &str) -> bool {
        self.mode != FocusMode::Focus || self.is_focus(sym)
    }
    /// Position size multiplier for a symbol.
    pub fn size_mult(&self, sym: &str) -> f64 {
        if self.mode == FocusMode::FocusPlus && !self.is_focus(sym) {
            self.other_size_mult.clamp(0.1, 1.0)
        } else {
            1.0
        }
    }
    /// Focus symbols are treated on index ETF terms (gap size, relative volume) unless the mode is wide.
    pub fn index_terms(&self, sym: &str) -> bool {
        self.mode != FocusMode::Wide && self.is_focus(sym)
    }
}

/// The raw feed recorder. Files live in the app data folder under `recordings/`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct RecorderCfg {
    pub enabled: bool,
    /// Daily files older than this many days are deleted.
    pub retention_days: u32,
    /// Oldest files are deleted first when the folder grows past this many megabytes.
    pub max_megabytes: u32,
}

impl Default for RecorderCfg {
    fn default() -> Self {
        RecorderCfg { enabled: true, retention_days: 14, max_megabytes: 2000 }
    }
}

/// Deep-curve sprint lane (paper only). Entry: real reserves 39 to 60 SOL, coin 40 to 120 slots old, at least 30 distinct
/// buyers, launch-slot wallets able to pull at most 16 SOL, no single wallet over 11 SOL. Exit: sell at 90% of graduation or
/// when the real reserve falls 20 SOL below entry or 40 SOL below its peak. Source: one 48 hour replay with 7 sprint trades
/// (WhoIsTyfur/makefun-memecoin-backtest-48h): UNVERIFIED, the lane exists to measure it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct Sprint {
    pub enabled: bool,
    pub style: String,
    pub real_sol_min: f64,
    pub real_sol_max: f64,
    pub min_age_slots: u64,
    pub max_age_slots: u64,
    pub min_buyers: u32,
    pub max_launch_slot_pull_sol: f64,
    pub max_single_wallet_pull_sol: f64,
    /// Exit when real reserves fall this many SOL below the entry reserve.
    pub stop_below_entry_sol: f64,
    /// Exit when real reserves fall this many SOL below the peak reserve seen since entry.
    pub stop_below_peak_sol: f64,
    /// Longest hold for this lane (the main lane's 300 s is far too short for a coin to climb 39 to 76 SOL).
    pub max_hold_seconds: u32,
    pub max_open: u32,
}

impl Sprint {
    /// The config the sprint lane runs on: the shipped config with the percent stops, the take-profit ladder and the fade exits
    /// switched off and SOL-reserve stops switched on. Still on: dev sell, cabal dump, slow rug, migration and the sell at 90% of
    /// graduation (SPEC 11b #9). Only the exits change here; Scam Shield and the entry gates are never part of a lane's config.
    pub fn lane_config(&self, base: &Config) -> Config {
        let mut c = base.clone();
        let e = &mut c.exits;
        e.tranches = vec![];
        e.trailing_stop_pct = 100.0;
        e.soft_stop_pct = -100.0;
        e.hard_stop_pct = -100.0;
        e.sell_below_average_entry = false;
        e.max_hold_seconds = self.max_hold_seconds;
        e.stall_exit.from_seconds = 1_000_000;
        e.stall_exit.to_seconds = 1_000_001;
        e.bleeder_exit.after_seconds = 1_000_000;
        e.volume_taper.last_below_baseline_pct = 0.0;
        e.momentum_death.min_buys_per_minute = 0.0;
        e.whale_sell_pct_of_curve = 1000.0;
        e.reserve_stops = Some(ReserveStops { below_entry_sol: self.stop_below_entry_sol, below_peak_sol: self.stop_below_peak_sol });
        c
    }
}

impl Default for Sprint {
    fn default() -> Self {
        Sprint {
            enabled: true,
            style: "deep-sprint".into(),
            real_sol_min: 39.0,
            real_sol_max: 60.0,
            min_age_slots: 40,
            max_age_slots: 120,
            min_buyers: 30,
            max_launch_slot_pull_sol: 16.0,
            max_single_wallet_pull_sol: 11.0,
            stop_below_entry_sol: 20.0,
            stop_below_peak_sol: 40.0,
            max_hold_seconds: 600,
            max_open: 3,
        }
    }
}

// ---------------------------------------------------------------- strategy lanes (SPEC 6d)

/// Slow "confirm, then ride to graduation" lane (research S1, nathen-long/pumpfun-graduation-lab, self-reported, unverified). It breaks the
/// old 5 minute rule on purpose: it is a slow strategy, so its max hold is 45 minutes.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct GradConfirm {
    pub enabled: bool,
    pub style: String,
    /// Curve progress (real SOL / 85) that starts the confirmation.
    pub entry_pct: f64,
    /// It must hold at or above the line for this long (seconds).
    pub hold_secs: u32,
    /// Abandon the coin for good if progress falls this many points below the line.
    pub abandon_drop_pts: f64,
    /// ...or below this progress, whichever is higher.
    pub abandon_floor_pct: f64,
    /// Do not buy when progress is already more than this many points above the line.
    pub max_above_pts: f64,
    pub min_age_secs: u32,
    /// Protective exit: progress falls this many points below the entry progress.
    pub stop_drop_pts: f64,
    pub max_hold_seconds: u32,
    pub max_open: u32,
}

impl Default for GradConfirm {
    fn default() -> Self {
        GradConfirm { enabled: true, style: "grad-confirm".into(), entry_pct: 55.0, hold_secs: 60, abandon_drop_pts: 20.0, abandon_floor_pct: 30.0, max_above_pts: 20.0, min_age_secs: 10, stop_drop_pts: 20.0, max_hold_seconds: 2700, max_open: 5 }
    }
}

/// Early crowd lane (research S1, S2, S5 of the web pass: mahad1z/memecoin-survival, quantbloc and bitquery write-ups). Decides once, at 5 minutes.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct EarlyCrowd {
    pub enabled: bool,
    pub style: String,
    pub decision_secs: u32,
    /// Distinct wallets that traded in the first `decisionSecs` seconds.
    pub min_traders: u32,
    /// A coin whose creation block holds this many OTHER wallets or more is skipped.
    pub max_block0_wallets: u32,
    /// Skip when this share of the supply (or more) was bought in the creation block.
    pub max_block0_supply_pct: f64,
    /// A Telegram link counts as this many extra traders (a bonus, never required).
    pub telegram_bonus_traders: u32,
    /// Skip a coin that has already fallen this far from its peak.
    pub max_drop_from_peak_pct: f64,
    /// GMGN-style trailing ladder: from +50% trail 10%, from +100% trail 15%.
    pub ladder: Vec<LadderStep>,
    pub stop_pct: f64,
    pub max_hold_seconds: u32,
    pub max_open: u32,
}

impl Default for EarlyCrowd {
    fn default() -> Self {
        EarlyCrowd { enabled: true, style: "early-crowd".into(), decision_secs: 300, min_traders: 21, max_block0_wallets: 20, max_block0_supply_pct: 50.0, telegram_bonus_traders: 3, max_drop_from_peak_pct: 40.0, ladder: vec![LadderStep { at_pct: 50.0, trail_pct: 10.0 }, LadderStep { at_pct: 100.0, trail_pct: 15.0 }], stop_pct: -30.0, max_hold_seconds: 900, max_open: 3 }
    }
}

/// Breakout lane (research S8, Fajargh second-wave ride, self-reported, window dependent).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct Breakout {
    pub enabled: bool,
    pub style: String,
    pub min_real_sol: f64,
    /// The price must be this many percent above its high of the last `lookbackSlots` slots.
    pub breakout_pct: f64,
    pub lookback_slots: u64,
    /// Used when trade slots are not known.
    pub lookback_secs_fallback: u32,
    pub min_age_secs: u32,
    pub trail_pct: f64,
    pub stop_pct: f64,
    pub max_hold_seconds: u32,
    pub max_open: u32,
}

impl Default for Breakout {
    fn default() -> Self {
        Breakout { enabled: true, style: "breakout".into(), min_real_sol: 20.0, breakout_pct: 2.0, lookback_slots: 60, lookback_secs_fallback: 24, min_age_secs: 60, trail_pct: 10.0, stop_pct: -12.0, max_hold_seconds: 600, max_open: 3 }
    }
}

/// Second wave lane (research S6: bayu-okto "Ignition" and lopeprof-design "Arus Pulih", offline sims, self-reported).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct SecondWave {
    pub enabled: bool,
    pub style: String,
    /// The coin must have reached this multiple of its launch price...
    pub min_run_multiple: f64,
    /// ...then given back more than this share of its peak price.
    pub giveback_pct: f64,
    pub flow_window_secs: u32,
    /// Net buy flow (buys minus sells, in SOL) over the window must be above this...
    pub min_net_flow_sol: f64,
    /// ...with at least this many distinct buyers in the window.
    pub min_buyers: u32,
    pub min_age_secs: u32,
    pub tp1_pct: f64,
    pub tp1_sell_pct: f64,
    pub trail_pct: f64,
    pub stop_pct: f64,
    pub max_hold_seconds: u32,
    pub max_open: u32,
}

impl Default for SecondWave {
    fn default() -> Self {
        SecondWave { enabled: true, style: "second-wave".into(), min_run_multiple: 2.0, giveback_pct: 50.0, flow_window_secs: 30, min_net_flow_sol: 1.0, min_buyers: 5, min_age_secs: 60, tp1_pct: 50.0, tp1_sell_pct: 50.0, trail_pct: 15.0, stop_pct: -25.0, max_hold_seconds: 600, max_open: 3 }
    }
}


// ---- the added lanes (SPEC 6d, second batch). All paper only. Every number is our own starting guess, untested.

/// Sweep and reclaim (adapted from TJR's forex/futures "liquidity sweep" idea; no proven edge on bonding curves). 5 s candles.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct SweepReclaim {
    pub enabled: bool,
    pub style: String,
    pub candle_secs: u32,
    /// The swing low is the lowest low of this many candles.
    pub swing_lookback: u32,
    /// A candle low must break the swing low by at least this many percent.
    pub min_sweep_pct: f64,
    /// ...and price must close back above the swing low within this many candles.
    pub reclaim_within: u32,
    /// Buy SOL must be at least this many times sell SOL in the reclaim candles.
    pub min_flow_ratio: f64,
    pub min_buyers: u32,
    /// Curve SOL must be higher than this many seconds earlier.
    pub curve_rising_secs: u32,
    pub stop_buffer_pct: f64,
    /// Target in multiples of R (R = entry minus stop).
    pub target_r: f64,
    /// Skip when the stop is further than this many percent below the entry.
    pub max_stop_pct: f64,
    pub min_age_secs: u32,
    pub size_sol: f64,
    pub max_hold_seconds: u32,
    pub max_open: u32,
}

impl Default for SweepReclaim {
    fn default() -> Self {
        SweepReclaim { enabled: true, style: "sweep-reclaim".into(), candle_secs: 5, swing_lookback: 12, min_sweep_pct: 0.5, reclaim_within: 3, min_flow_ratio: 2.0, min_buyers: 3, curve_rising_secs: 60, stop_buffer_pct: 0.5, target_r: 2.0, max_stop_pct: 15.0, min_age_secs: 60, size_sol: 0.1, max_hold_seconds: 600, max_open: 3 }
    }
}

/// Break of structure then a fair value gap pullback (adapted from TJR; no proven edge on bonding curves). 15 s candles.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct BosFvg {
    pub enabled: bool,
    pub style: String,
    pub candle_secs: u32,
    /// Break of structure: a close above the high of this many earlier candles.
    pub bos_lookback: u32,
    /// The middle candle of the gap must have a body at least this many times the average body.
    pub min_body_mult: f64,
    /// Price must come back to the gap midpoint within this many seconds of the break.
    pub entry_window_secs: u32,
    pub stop_buffer_pct: f64,
    pub half_at_r: f64,
    pub half_sell_pct: f64,
    pub final_r: f64,
    /// After the half is sold, the stop trails under the lowest low of this many finished candles.
    pub trail_candles: u32,
    pub max_stop_pct: f64,
    pub min_age_secs: u32,
    pub size_sol: f64,
    pub max_hold_seconds: u32,
    pub max_open: u32,
}

impl Default for BosFvg {
    fn default() -> Self {
        BosFvg { enabled: true, style: "bos-fvg".into(), candle_secs: 15, bos_lookback: 8, min_body_mult: 2.0, entry_window_secs: 180, stop_buffer_pct: 0.5, half_at_r: 2.0, half_sell_pct: 50.0, final_r: 3.0, trail_candles: 4, max_stop_pct: 25.0, min_age_secs: 60, size_sol: 0.1, max_hold_seconds: 900, max_open: 3 }
    }
}

/// Momentum after proof (generic heuristic; the Megga research found no actual rules, so this is NOT his method).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct ProofMomentum {
    pub enabled: bool,
    pub style: String,
    pub min_progress_pct: f64,
    pub max_progress_pct: f64,
    pub min_buyers: u32,
    pub min_buy_sell_ratio: f64,
    pub ratio_window_secs: u32,
    pub max_creator_pct: f64,
    pub tp1_pct: f64,
    pub tp1_sell_pct: f64,
    pub trail_pct: f64,
    pub stop_pct: f64,
    /// Close when this old and still under `timeStopMinPct`.
    pub time_stop_secs: u32,
    pub time_stop_min_pct: f64,
    pub size_sol: f64,
    pub max_hold_seconds: u32,
    pub max_open: u32,
}

impl Default for ProofMomentum {
    fn default() -> Self {
        ProofMomentum { enabled: true, style: "proof-momentum".into(), min_progress_pct: 35.0, max_progress_pct: 60.0, min_buyers: 40, min_buy_sell_ratio: 1.5, ratio_window_secs: 300, max_creator_pct: 5.0, tp1_pct: 100.0, tp1_sell_pct: 50.0, trail_pct: 30.0, stop_pct: -30.0, time_stop_secs: 900, time_stop_min_pct: 15.0, size_sol: 0.1, max_hold_seconds: 1800, max_open: 3 }
    }
}

/// Dip reclaim (generic heuristic): a coin that reached high progress, pulled back, and turns up again.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct DipReclaim {
    pub enabled: bool,
    pub style: String,
    pub min_peak_progress_pct: f64,
    pub min_pullback_pct: f64,
    pub max_pullback_pct: f64,
    pub candle_secs: u32,
    pub min_buy_sell_ratio: f64,
    pub ratio_window_secs: u32,
    pub stop_buffer_pct: f64,
    pub tp1_pct: f64,
    pub tp1_sell_pct: f64,
    pub trail_pct: f64,
    /// Widest loss allowed; the stop below the pullback low is used when it is closer.
    pub stop_pct: f64,
    pub time_stop_secs: u32,
    pub time_stop_min_pct: f64,
    pub size_sol: f64,
    pub max_hold_seconds: u32,
    pub max_open: u32,
}

impl Default for DipReclaim {
    fn default() -> Self {
        DipReclaim { enabled: true, style: "dip-reclaim".into(), min_peak_progress_pct: 70.0, min_pullback_pct: 20.0, max_pullback_pct: 35.0, candle_secs: 60, min_buy_sell_ratio: 1.3, ratio_window_secs: 300, stop_buffer_pct: 0.5, tp1_pct: 100.0, tp1_sell_pct: 50.0, trail_pct: 30.0, stop_pct: -30.0, time_stop_secs: 900, time_stop_min_pct: 15.0, size_sol: 0.1, max_hold_seconds: 1800, max_open: 3 }
    }
}

/// Attention early (inspired by traders' public talk about being early on coins people are talking about; no exact rules were
/// published, every threshold is our guess). Needs an X community score above the running median plus a spread; with no score it skips.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct AttentionEarly {
    pub enabled: bool,
    pub style: String,
    pub min_progress_pct: f64,
    pub max_progress_pct: f64,
    pub min_buyers: u32,
    pub window_secs: u32,
    pub min_buy_sell_ratio: f64,
    pub tp1_pct: f64,
    pub tp1_sell_pct: f64,
    pub trail_pct: f64,
    pub stop_pct: f64,
    pub time_stop_secs: u32,
    pub time_stop_min_pct: f64,
    pub size_sol: f64,
    pub max_hold_seconds: u32,
    pub max_open: u32,
}

impl Default for AttentionEarly {
    fn default() -> Self {
        AttentionEarly { enabled: true, style: "attention-early".into(), min_progress_pct: 8.0, max_progress_pct: 30.0, min_buyers: 25, window_secs: 60, min_buy_sell_ratio: 2.0, tp1_pct: 100.0, tp1_sell_pct: 50.0, trail_pct: 25.0, stop_pct: -30.0, time_stop_secs: 300, time_stop_min_pct: 20.0, size_sol: 0.1, max_hold_seconds: 900, max_open: 3 }
    }
}

/// Attention early plus clean-launch filters, run beside `attention-early` to measure what the filters add.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct AttentionClean {
    pub enabled: bool,
    pub style: String,
    pub max_creator_pct: f64,
    /// The biggest holder that is not the curve may hold at most this share of the supply.
    pub max_top_holder_pct: f64,
    /// At most this many buys by other wallets in the creation slot.
    pub max_creation_slot_buys: u32,
    pub size_sol: f64,
    pub max_open: u32,
}

impl Default for AttentionClean {
    fn default() -> Self {
        AttentionClean { enabled: true, style: "attention-early-clean".into(), max_creator_pct: 5.0, max_top_holder_pct: 8.0, max_creation_slot_buys: 3, size_sol: 0.1, max_open: 3 }
    }
}

/// Quick scalp (inspired by a trader who talks about small quick profits on small coins; no exact rules published). Few positions on purpose.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct QuickScalp {
    pub enabled: bool,
    pub style: String,
    pub max_progress_pct: f64,
    pub min_buyers: u32,
    pub window_secs: u32,
    pub min_buy_sell_ratio: f64,
    pub max_creator_pct: f64,
    pub tp_pct: f64,
    pub stop_pct: f64,
    pub time_stop_secs: u32,
    pub time_stop_min_pct: f64,
    pub size_sol: f64,
    pub max_hold_seconds: u32,
    /// A concentration test: at most this many at once.
    pub max_open: u32,
}

impl Default for QuickScalp {
    fn default() -> Self {
        QuickScalp { enabled: true, style: "quick-scalp".into(), max_progress_pct: 60.0, min_buyers: 25, window_secs: 60, min_buy_sell_ratio: 1.5, max_creator_pct: 10.0, tp_pct: 25.0, stop_pct: -15.0, time_stop_secs: 180, time_stop_min_pct: 5.0, size_sol: 0.1, max_hold_seconds: 600, max_open: 2 }
    }
}


/// Setuh's "community dip" method ("How I Turned $50 into $500,000", Setuh). His stated rules, a sourced claim and not a verified result:
/// only community coins, age under 40 minutes, dev under 5%, insiders under 20%, at least 10 real traders, market cap at least $8k,
/// then buy the 40-50% dip after an all-time high of 2x or more; sell half at +40%, trail 15%, leave at once when the price is under the
/// entry by more than the fees plus 2%.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct SetuhDip {
    pub enabled: bool,
    pub style: String,
    pub max_age_mins: u32,
    pub max_creator_pct: f64,
    pub max_insiders_pct: f64,
    pub min_traders: u32,
    /// A wallet with this many trades or more on the coin is treated as a bot and not counted as a trader.
    pub bot_trade_count: u32,
    /// $8k at the configured SOL price of about $150 is about 53 SOL; 55 SOL is used so the line does not move with the SOL price.
    pub min_mcap_sol: f64,
    pub min_ath_mult: f64,
    pub min_dip_pct: f64,
    pub max_dip_pct: f64,
    pub tp1_pct: f64,
    pub tp1_sell_pct: f64,
    pub trail_pct: f64,
    /// Fees (about 4.5% round trip) plus 2%: leave at once under this.
    pub stop_pct: f64,
    pub size_sol: f64,
    pub max_hold_seconds: u32,
    pub max_open: u32,
}

impl Default for SetuhDip {
    fn default() -> Self {
        SetuhDip { enabled: true, style: "setuh-dip".into(), max_age_mins: 40, max_creator_pct: 5.0, max_insiders_pct: 20.0, min_traders: 10, bot_trade_count: 25, min_mcap_sol: 55.0, min_ath_mult: 2.0, min_dip_pct: 40.0, max_dip_pct: 50.0, tp1_pct: 40.0, tp1_sell_pct: 50.0, trail_pct: 15.0, stop_pct: -6.5, size_sol: 0.1, max_hold_seconds: 1800, max_open: 3 }
    }
}

/// Monty's "buy the pullback, not the spike" ("Full Memecoin Trading Course", Monty; the same idea from Insentos and TJR). After a
/// momentum or attention signal, wait for a 10-20% pullback within 3 minutes and buy that. Two arms: initials out at +100% (TJR and
/// Insentos: cover initials at 2x) and at +200% (Monty: initials at 3 to 5x).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct MontyDip {
    pub enabled: bool,
    pub style: String,
    /// The signal: this many distinct buyers within `signalWindowSecs`, with buys over sells at least `signalRatio`.
    pub signal_buyers: u32,
    pub signal_window_secs: u32,
    pub signal_ratio: f64,
    pub min_pullback_pct: f64,
    pub max_pullback_pct: f64,
    /// The pullback must come within this many seconds of the signal.
    pub window_secs: u32,
    /// A move of this many times in one go (5k to 20k is 4x) with no pullback is skipped.
    pub vertical_mult: f64,
    pub tp1_pct: f64,
    pub tp1_sell_pct: f64,
    pub trail_pct: f64,
    pub stop_pct: f64,
    pub size_sol: f64,
    pub max_hold_seconds: u32,
    pub max_open: u32,
}

impl Default for MontyDip {
    fn default() -> Self {
        MontyDip { enabled: true, style: "monty-dip-entry".into(), signal_buyers: 25, signal_window_secs: 60, signal_ratio: 2.0, min_pullback_pct: 10.0, max_pullback_pct: 20.0, window_secs: 180, vertical_mult: 4.0, tp1_pct: 100.0, tp1_sell_pct: 50.0, trail_pct: 25.0, stop_pct: -30.0, size_sol: 0.1, max_hold_seconds: 900, max_open: 3 }
    }
}

impl MontyDip {
    /// The arm that takes its initials at +200%.
    pub fn arm_3x() -> MontyDip {
        MontyDip { style: "monty-dip-entry-3x".into(), tp1_pct: 200.0, ..MontyDip::default() }
    }
}

/// Experiment: do not enter momentum-type lanes on a coin that is already this far along the curve (not graduation confirm, which sells
/// at 90% by design, and not the deep sprint). Off by default. Every skip is logged.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct SkipNearGraduation {
    pub enabled: bool,
    pub at_progress_pct: f64,
}

impl Default for SkipNearGraduation {
    fn default() -> Self {
        SkipNearGraduation { enabled: false, at_progress_pct: 85.0 }
    }
}

/// The "above the running median plus a spread" bar for the attention lanes, from the X scores this app has seen.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct XBar {
    /// Fewer scores seen than this and there is no bar yet, so the attention lanes skip.
    pub min_samples: u32,
    /// Bar = median + this many standard deviations.
    pub sd_mult: f64,
    /// How many recent scores the running numbers use.
    pub window: u32,
}

impl Default for XBar {
    fn default() -> Self {
        XBar { min_samples: 20, sd_mult: 1.0, window: 200 }
    }
}

/// The one standard exit: the random-entry control lane trades it, and the recorded-coin labels are judged by it. Take all of it
/// at +50%, stop at -30%, leave after 5 minutes. The insider exits (creator sell, whale, cabal dump, slow rug, migration) stay on.
pub const STANDARD_TP_PCT: f64 = 50.0;
pub const STANDARD_STOP_PCT: f64 = -30.0;
pub const STANDARD_HOLD_SECS: u32 = 300;

/// The random-entry control lane (paper only). It buys a random small share of the coins that pass the same checks as every
/// other lane, at a random age, and sells by the standard exit. It is the baseline: a lane that does not beat it has shown
/// nothing. It is not filtered by the learned score or the allocator, never paused for losing and not in the profit totals.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct RandomControl {
    pub enabled: bool,
    pub style: String,
    /// Share of all coins that are picked, percent. Chosen from the coin's address, so live and replay pick the same ones.
    pub sample_pct: f64,
    pub min_age_secs: u32,
    pub max_age_secs: u32,
    pub size_sol: f64,
    pub max_open: u32,
}

impl Default for RandomControl {
    fn default() -> Self {
        RandomControl { enabled: true, style: "random-control".into(), sample_pct: 2.0, min_age_secs: 60, max_age_secs: 600, size_sol: 0.1, max_open: 3 }
    }
}

/// What the generic lane list needs to know about an added lane.
#[derive(Debug, Clone)]
pub struct ExtraLane {
    pub style: String,
    pub enabled: bool,
    pub max_hold_seconds: u32,
    pub max_open: u32,
    pub size_sol: f64,
}

/// The Strategy allocator (paper only): steers paper position size and open positions toward the lanes that work, per market mode.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct AllocatorCfg {
    pub enabled: bool,
    /// The smallest share of a lane's size (and the one open slot it always keeps) while it explores or loses, in percent.
    pub exploration_floor_pct: f64,
    /// Closed trades a lane (or a lane in one market mode) needs before it is judged winning or losing.
    pub min_trades: u32,
    /// Forgetting: a trade counts half as much after this many newer ones. 0 (default) weighs every trade the same.
    pub half_life_trades: u32,
}

impl Default for AllocatorCfg {
    fn default() -> Self {
        AllocatorCfg { enabled: true, exploration_floor_pct: 5.0, min_trades: 30, half_life_trades: 0 }
    }
}

impl AllocatorCfg {
    pub fn check(&self) -> Result<(), String> {
        if self.half_life_trades != 0 && !(20..=1000).contains(&self.half_life_trades) {
            return Err("strategies.allocator: the half life is 0 (off) or between 20 and 1000 trades".into());
        }
        if !self.exploration_floor_pct.is_finite() || !(1.0..=50.0).contains(&self.exploration_floor_pct) || !(10..=500).contains(&self.min_trades) {
            return Err("strategies.allocator: the exploration floor is between 1 and 50 percent and the minimum trades between 10 and 500".into());
        }
        Ok(())
    }
}

/// A live paper lane whose 95% range of the mean return is entirely below 0 after enough trades is paused (new entries only).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct AutoPause {
    pub enabled: bool,
    pub min_trades: u32,
    /// The momentum lane is the baseline (and feeds the learning loop), so it is only paused when this is on.
    pub include_momentum: bool,
}

impl Default for AutoPause {
    fn default() -> Self {
        AutoPause { enabled: true, min_trades: 30, include_momentum: false }
    }
}

/// The Strategy Lab: replays recorded feed files through every lane.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct LabCfg {
    /// Entry delays to test, milliseconds. The first one is the headline, the last one is the "slow fill" column.
    pub delays_ms: Vec<i64>,
    /// Fewer trades than this and the verdict is "Not enough trades".
    pub min_trades: u32,
    /// Use the last N days of recordings (0 = all).
    pub default_days: u32,
    pub buy_fail_pct: f64,
    pub sell_fail_pct: f64,
}

impl Default for LabCfg {
    fn default() -> Self {
        LabCfg { delays_ms: vec![1000, 2500], min_trades: 30, default_days: 0, buy_fail_pct: 10.0, sell_fail_pct: 15.0 }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct Strategies {
    pub grad_confirm: GradConfirm,
    pub early_crowd: EarlyCrowd,
    pub breakout: Breakout,
    pub second_wave: SecondWave,
    pub sweep_reclaim: SweepReclaim,
    pub bos_fvg: BosFvg,
    pub proof_momentum: ProofMomentum,
    pub dip_reclaim: DipReclaim,
    pub attention_early: AttentionEarly,
    pub attention_early_clean: AttentionClean,
    pub quick_scalp: QuickScalp,
    pub setuh_dip: SetuhDip,
    pub monty_dip_entry: MontyDip,
    pub monty_dip_entry_3x: MontyDip,
    /// Narrative and meta lanes (SPEC 6e): beta plays under an active meta's runner, and the runner's own dip.
    pub meta_beta: MetaBeta,
    pub meta_runner_dip: MetaRunnerDip,
    /// A coin a followed X account just named (SPEC 4e-2).
    pub x_thesis: XThesis,
    /// The existing momentum entry plus a trader preset, so the Lab can compare the presets.
    pub setuh_preset_momentum: PresetMomentum,
    pub tjr_preset_momentum: PresetMomentum,
    /// The random-entry baseline every lane is compared with.
    pub random_control: RandomControl,
    /// Meta detection (themes, active metas, the vamp guard).
    pub meta: MetaCfg,
    /// The Axiom preset numbers the traders state.
    pub presets: PresetsCfg,
    pub structure: StructureCfg,
    pub recheck: RecheckCfg,
    /// Per-lane overrides of the structure filter, the re-check and the preset (see `opts_for` for the shipped defaults).
    pub lane_options: std::collections::BTreeMap<String, LaneOpts>,
    /// The main lane's entry thresholds, copied from `observation` and `entry` when the config is loaded (not a setting).
    #[serde(skip)]
    pub momentum_ref: MomentumRef,
    /// The four adapted lanes (sweep-reclaim, bos-fvg, proof-momentum, dip-reclaim) reject a setup whose round-trip cost is more than
    /// this share of R (the distance to the stop). 0 turns the rule off.
    pub max_cost_pct_of_r: f64,
    pub skip_near_graduation: SkipNearGraduation,
    pub x_bar: XBar,
    /// How long a coin is watched for the slow lanes (minutes from launch), and when a silent coin is dropped.
    pub watch_max_minutes: u32,
    pub idle_drop_minutes: u32,
    pub auto_pause: AutoPause,
    pub allocator: AllocatorCfg,
    pub lab: LabCfg,
}

impl Default for Strategies {
    fn default() -> Self {
        Strategies { grad_confirm: GradConfirm::default(), early_crowd: EarlyCrowd::default(), breakout: Breakout::default(), second_wave: SecondWave::default(), sweep_reclaim: SweepReclaim::default(), bos_fvg: BosFvg::default(), proof_momentum: ProofMomentum::default(), dip_reclaim: DipReclaim::default(), attention_early: AttentionEarly::default(), attention_early_clean: AttentionClean::default(), quick_scalp: QuickScalp::default(), setuh_dip: SetuhDip::default(), monty_dip_entry: MontyDip::default(), monty_dip_entry_3x: MontyDip::arm_3x(), meta_beta: MetaBeta::default(), meta_runner_dip: MetaRunnerDip::default(), x_thesis: XThesis::default(), setuh_preset_momentum: PresetMomentum::setuh(), tjr_preset_momentum: PresetMomentum::tjr(), random_control: RandomControl::default(), meta: MetaCfg::default(), presets: PresetsCfg::default(), structure: StructureCfg::default(), recheck: RecheckCfg::default(), lane_options: Default::default(), momentum_ref: MomentumRef::default(), max_cost_pct_of_r: 20.0, skip_near_graduation: SkipNearGraduation::default(), x_bar: XBar::default(), watch_max_minutes: 30, idle_drop_minutes: 4, auto_pause: AutoPause::default(), allocator: AllocatorCfg::default(), lab: LabCfg::default() }
    }
}


// ---------------------------------------------------------------- narrative and meta lanes, presets, structure, re-check (SPEC 6e)

/// Meta detection. A "meta" is at least `minCoins` live coins on one theme within `windowMins` minutes whose combined volume is above
/// `minVolumeSol`. The runner is the theme's coin with the highest market cap. Every number is our own starting guess; the idea of a
/// runner with betas is Megga's, Monty's, Insentos's and Spyzer's (stated, not verified).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct MetaCfg {
    pub enabled: bool,
    pub window_mins: u32,
    pub min_coins: u32,
    /// Combined trade volume (SOL) of the theme's coins in the window.
    pub min_volume_sol: f64,
    /// Shortest keyword that can name a theme.
    pub min_theme_len: u32,
    /// Vamp guard (Spyzer: "is it the right coin yet"): skip a coin when another coin of the same theme matches the theme's name or link better and is gaining.
    pub vamp_guard: bool,
    /// A metas older than this since its last trade of the runner is dropped from the list (minutes).
    pub keep_mins: u32,
}

impl Default for MetaCfg {
    fn default() -> Self {
        MetaCfg { enabled: true, window_mins: 60, min_coins: 3, min_volume_sol: 30.0, min_theme_len: 3, vamp_guard: true, keep_mins: 30 }
    }
}

/// Beta play under a meta's runner (Megga: "one main runner and betas"; Monty: "a well-made beta play for a clean 2-3x"; Spyzer: "a beta
/// reaches at most about 10% of the runner's market cap"). Exits as asked: half off at +100%, trail 25%, -30% stop, and out when the
/// runner has fallen 40% from its peak (the meta is dying).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct MetaBeta {
    pub enabled: bool,
    pub style: String,
    /// The beta's market cap must be at most this share of the runner's.
    pub max_runner_mcap_pct: f64,
    /// Rising buys: distinct buyers in the last `windowSecs` at least this many, and more buys than in the window before it.
    pub min_buyers: u32,
    pub window_secs: u32,
    pub tp1_pct: f64,
    pub tp1_sell_pct: f64,
    pub trail_pct: f64,
    pub stop_pct: f64,
    /// Sell everything when the runner is this far under its peak.
    pub runner_drop_exit_pct: f64,
    pub size_sol: f64,
    pub max_hold_seconds: u32,
    pub max_open: u32,
}

impl Default for MetaBeta {
    fn default() -> Self {
        MetaBeta { enabled: true, style: "meta-beta".into(), max_runner_mcap_pct: 10.0, min_buyers: 6, window_secs: 60, tp1_pct: 100.0, tp1_sell_pct: 50.0, trail_pct: 25.0, stop_pct: -30.0, runner_drop_exit_pct: 40.0, size_sol: 0.1, max_hold_seconds: 1800, max_open: 3 }
    }
}

/// The x-thesis lane (SPEC 4e-2): a coin a followed X account just named. NOT copy trading: the post is a narrative signal, and the lane
/// waits for a pullback so it never buys the spike the post causes. Every number is a starting guess.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct XThesis {
    pub enabled: bool,
    pub style: String,
    /// Enter only within this many minutes of the post.
    pub entry_window_mins: u32,
    /// Wait for a pullback of at least this much from the high since the post...
    pub min_pullback_pct: f64,
    /// ...or buy in the first `fastWindowSecs` after the post when the price moved less than this much since the post.
    pub fast_window_secs: u32,
    pub max_move_fast_pct: f64,
    /// The coin's own market cap must be at most this (SOL).
    pub max_mcap_sol: f64,
    pub tp1_pct: f64,
    pub tp1_sell_pct: f64,
    pub trail_pct: f64,
    pub stop_pct: f64,
    pub size_sol: f64,
    pub max_hold_seconds: u32,
    pub max_open: u32,
}

impl Default for XThesis {
    fn default() -> Self {
        XThesis { enabled: true, style: "x-thesis".into(), entry_window_mins: 10, min_pullback_pct: 10.0, fast_window_secs: 120, max_move_fast_pct: 25.0, max_mcap_sol: 100.0, tp1_pct: 60.0, tp1_sell_pct: 50.0, trail_pct: 20.0, stop_pct: -25.0, size_sol: 0.06, max_hold_seconds: 1200, max_open: 2 }
    }
}

/// The meta leader on a dip (Setuh's dip rule applied to the runner of an active meta).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct MetaRunnerDip {
    pub enabled: bool,
    pub style: String,
    pub min_dip_pct: f64,
    pub max_dip_pct: f64,
    /// The runner must have made a high at least this many times its launch price (Setuh: 2x).
    pub min_ath_mult: f64,
    pub tp1_pct: f64,
    pub tp1_sell_pct: f64,
    pub trail_pct: f64,
    pub stop_pct: f64,
    pub size_sol: f64,
    pub max_hold_seconds: u32,
    pub max_open: u32,
}

impl Default for MetaRunnerDip {
    fn default() -> Self {
        MetaRunnerDip { enabled: true, style: "meta-runner-dip".into(), min_dip_pct: 40.0, max_dip_pct: 50.0, min_ath_mult: 2.0, tp1_pct: 40.0, tp1_sell_pct: 50.0, trail_pct: 15.0, stop_pct: -6.5, size_sol: 0.1, max_hold_seconds: 1800, max_open: 2 }
    }
}

/// The existing momentum entry (score at the observation, the entry gates) plus a trader preset.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct PresetMomentum {
    pub enabled: bool,
    pub style: String,
    /// setuh or tjr
    pub preset: String,
    /// The momentum entry is decided in the observation window; this lane keeps looking for this many seconds after the minimum age.
    pub decide_within_secs: u32,
    pub size_sol: f64,
    pub max_hold_seconds: u32,
    pub max_open: u32,
}

impl PresetMomentum {
    pub fn setuh() -> Self {
        PresetMomentum { enabled: true, style: "setuh-preset-momentum".into(), preset: "setuh".into(), decide_within_secs: 60, size_sol: 0.1, max_hold_seconds: 300, max_open: 3 }
    }
    pub fn tjr() -> Self {
        PresetMomentum { enabled: true, style: "tjr-preset-momentum".into(), preset: "tjr".into(), decide_within_secs: 60, size_sol: 0.1, max_hold_seconds: 300, max_open: 3 }
    }
}

impl Default for PresetMomentum {
    fn default() -> Self {
        PresetMomentum::setuh()
    }
}

/// The main lane's entry thresholds as the preset lanes need them (copied from `observation` and `entry` at load, so the preset lanes
/// run the same momentum entry as the baseline).
#[derive(Debug, Clone, PartialEq)]
pub struct MomentumRef {
    pub observation: Observation,
    pub entry: Entry,
    pub min_market_cap_sol: f64,
}

impl Default for MomentumRef {
    fn default() -> Self {
        MomentumRef {
            observation: Observation { min_score: 80.0, min_unique_buyers: 5, min_buy_sell_ratio: 2.0, min_price_change_pct: 5.0 },
            entry: Entry {
                style: "momentum".into(),
                min_buy_sell_ratio: 2.0,
                min_unique_buyers30s: 5,
                require_rising_volume_slope: true,
                curve_sol_min: 4.0,
                curve_sol_max: 40.0,
                min_holders: 15,
                max_creator_sold_pct_of_supply: 1.0,
                max_creator_sold_pct_of_holding: 25.0,
                min_age_seconds: 60,
                paper_variant: PaperVariant { style: "dip-40pct".into(), min_dip_pct: 40.0, max_dip_pct: 50.0, confirm_volume_expanding: true },
            },
            min_market_cap_sol: 0.0,
        }
    }
}

/// Setuh's Axiom preset (stated in "How I Turned $50 into $500,000").
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct SetuhPreset {
    pub new_pairs_min_mcap_usd: f64,
    pub final_stretch_max_age_mins: f64,
    pub final_stretch_max_dev_pct: f64,
    pub final_stretch_max_insiders_pct: f64,
    pub final_stretch_min_pro_traders: u32,
    pub final_stretch_min_mcap_usd: f64,
    /// A wallet with this many trades or more on the coin does not count as a real trader (our stand-in for "pro traders").
    pub pro_trader_bot_trade_count: u32,
}

impl Default for SetuhPreset {
    fn default() -> Self {
        SetuhPreset { new_pairs_min_mcap_usd: 7000.0, final_stretch_max_age_mins: 40.0, final_stretch_max_dev_pct: 5.0, final_stretch_max_insiders_pct: 20.0, final_stretch_min_pro_traders: 10, final_stretch_min_mcap_usd: 8000.0, pro_trader_bot_trade_count: 25 }
    }
}

/// TJR and Insentos's Axiom preset (stated in their videos).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct TjrPreset {
    pub new_pairs_min_volume_usd: f64,
    pub final_stretch_min_mcap_usd: f64,
    pub migrated_min_liquidity_usd: f64,
    pub migrated_min_mcap_usd: f64,
    pub min_global_fees_sol: f64,
}

impl Default for TjrPreset {
    fn default() -> Self {
        TjrPreset { new_pairs_min_volume_usd: 50.0, final_stretch_min_mcap_usd: 15000.0, migrated_min_liquidity_usd: 1000.0, migrated_min_mcap_usd: 35000.0, min_global_fees_sol: 1.5 }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct PresetsCfg {
    pub setuh: SetuhPreset,
    pub tjr: TjrPreset,
    /// A coin at or above this curve progress counts as "final stretch" for the presets (our reading; below it is "new pairs").
    pub final_stretch_from_pct: f64,
}

impl Default for PresetsCfg {
    fn default() -> Self {
        PresetsCfg { setuh: SetuhPreset::default(), tjr: TjrPreset::default(), final_stretch_from_pct: 40.0 }
    }
}

/// Market structure (Spyzer): candle width the structure is read on.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct StructureCfg {
    pub candle_secs: u32,
}

impl Default for StructureCfg {
    fn default() -> Self {
        StructureCfg { candle_secs: 15 }
    }
}

/// "Would I buy this now" re-check while holding (Spyzer: "the difference between what you would buy now and what you hold is what you sell").
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct RecheckCfg {
    pub every_secs: u32,
    /// Sell part when the lane's entry score at the current price is under this share of its entry threshold.
    pub below_pct_of_threshold: f64,
    /// Share of what is left to sell (half).
    pub sell_fraction: f64,
}

impl Default for RecheckCfg {
    fn default() -> Self {
        RecheckCfg { every_secs: 30, below_pct_of_threshold: 50.0, sell_fraction: 0.5 }
    }
}

/// Per-lane options. A missing value means the shipped default of `Strategies::opts_for`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct LaneOpts {
    /// Buy only when the 15 s structure is not bearish.
    pub require_structure: Option<bool>,
    /// Re-run the lane's entry check every 30 s while holding and sell half if it now fails badly.
    pub recheck: Option<bool>,
    /// none, setuh or tjr.
    pub preset: Option<String>,
}

/// What a lane really runs with.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedOpts {
    pub require_structure: bool,
    pub recheck: bool,
    pub preset: String,
}

/// The market conditions risk dial (Spyzer: "read the conditions", "slow market, do less"; Monty and Insentos: "bear market, fewer runners").
/// Every threshold is our own starting guess.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct MarketModeCfg {
    pub enabled: bool,
    pub interval_secs: u32,
    /// Cold: multiply the trade size by this.
    pub cold_size_mult: f64,
    /// Cold: each lane may hold at most this share of its normal open positions (at least 1).
    pub cold_open_mult: f64,
    /// Cold: these lanes pause (the riskiest, the fresh-launch lanes).
    pub cold_paused_lanes: Vec<String>,
    /// Points needed: Hot at or above, Cold at or below (the negative of it).
    pub hot_points: f64,
    pub cold_points: f64,
    pub sol_24h_down_pct: f64,
    pub sol_24h_up_pct: f64,
    pub sol_7d_down_pct: f64,
    pub sol_7d_up_pct: f64,
    /// Recent value divided by the 7 day baseline: under the cold ratio is -1 point, over the hot ratio is +1 point.
    pub launches_cold_ratio: f64,
    pub launches_hot_ratio: f64,
    pub reach_cold_ratio: f64,
    pub reach_hot_ratio: f64,
    pub mcap_cold_ratio: f64,
    pub mcap_hot_ratio: f64,
    pub win_rate_cold_pct: f64,
    pub win_rate_hot_pct: f64,
    pub win_rate_min_trades: u32,
    pub win_rate_hours: u32,
    pub recent_hours: u32,
    pub baseline_days: u32,
    /// A baseline needs at least this many coins, or the trench factors count 0 and say so.
    pub min_baseline_coins: u32,
    /// The daily graduation rate (graduations over launches, from our own create and migration events): the last 24 hours against the
    /// baseline. At or under the cold ratio is -1 point, at or over the hot ratio is +1 point. Needs `gradRateMinLaunches` launches in the
    /// last 24 hours and in the baseline, else it counts 0 and says so.
    pub grad_rate_cold_ratio: f64,
    pub grad_rate_hot_ratio: f64,
    pub grad_rate_min_launches: u32,
}

impl Default for MarketModeCfg {
    fn default() -> Self {
        MarketModeCfg {
            enabled: true,
            interval_secs: 600,
            cold_size_mult: 0.5,
            cold_open_mult: 0.5,
            cold_paused_lanes: ["early-crowd", "attention-early", "attention-early-clean", "quick-scalp", "sweep-reclaim", "bos-fvg", "meta-beta"].iter().map(|s| s.to_string()).collect(),
            hot_points: 2.0,
            cold_points: 2.0,
            sol_24h_down_pct: -5.0,
            sol_24h_up_pct: 5.0,
            sol_7d_down_pct: -10.0,
            sol_7d_up_pct: 10.0,
            launches_cold_ratio: 0.7,
            launches_hot_ratio: 1.3,
            reach_cold_ratio: 0.6,
            reach_hot_ratio: 1.4,
            mcap_cold_ratio: 0.8,
            mcap_hot_ratio: 1.25,
            win_rate_cold_pct: 30.0,
            win_rate_hot_pct: 45.0,
            win_rate_min_trades: 20,
            win_rate_hours: 24,
            recent_hours: 6,
            baseline_days: 7,
            min_baseline_coins: 200,
            grad_rate_cold_ratio: 0.6,
            grad_rate_hot_ratio: 1.5,
            grad_rate_min_launches: 300,
        }
    }
}

/// Selling in pieces (Megga: "never clip 50% at once, sell into buys"; Spyzer).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct SliceCfg {
    pub enabled: bool,
    /// A sell that would move the curve price by more than this is split.
    pub trigger_impact_pct: f64,
    /// Each piece moves the price by at most this.
    pub chunk_impact_pct: f64,
    pub max_chunks: u32,
    /// Seconds between pieces (a random value in the range).
    pub gap_secs_min: u32,
    pub gap_secs_max: u32,
    /// After the pause, wait up to this long for a buy trade on the coin before the next piece goes out ("sell into buys").
    pub wait_for_buy_secs: u32,
}

impl Default for SliceCfg {
    fn default() -> Self {
        SliceCfg { enabled: true, trigger_impact_pct: 3.0, chunk_impact_pct: 1.0, max_chunks: 12, gap_secs_min: 3, gap_secs_max: 6, wait_for_buy_secs: 4 }
    }
}

impl Strategies {
    /// The lanes that have a "dip" entry: the structure filter is on by default for them.
    fn dip_style(&self, style: &str) -> bool {
        [&self.setuh_dip.style, &self.monty_dip_entry.style, &self.monty_dip_entry_3x.style, &self.dip_reclaim.style, &self.meta_runner_dip.style].iter().any(|s| s.as_str() == style)
    }

    /// The structure filter, the re-check and the preset a lane runs with: the shipped defaults, then `laneOptions`.
    /// Structure on by default for the dip lanes (Spyzer: only buy dips where the last higher low holds); re-check on by default for the
    /// slow lanes (graduation confirm, deep sprint, the meta lanes). A test lane (`shadow-x`) uses its lane's options.
    pub fn opts_for(&self, style: &str) -> ResolvedOpts {
        let base = style.strip_prefix("shadow-").unwrap_or(style);
        let slow = base == self.grad_confirm.style || base == "deep-sprint" || base == self.meta_beta.style || base == self.meta_runner_dip.style;
        let preset = if base == self.setuh_preset_momentum.style {
            self.setuh_preset_momentum.preset.clone()
        } else if base == self.tjr_preset_momentum.style {
            self.tjr_preset_momentum.preset.clone()
        } else {
            "none".to_string()
        };
        let mut r = ResolvedOpts { require_structure: self.dip_style(base), recheck: slow, preset };
        if let Some(o) = self.lane_options.get(base) {
            if let Some(v) = o.require_structure {
                r.require_structure = v;
            }
            if let Some(v) = o.recheck {
                r.recheck = v;
            }
            if let Some(v) = &o.preset {
                r.preset = v.clone();
            }
        }
        r
    }

    /// Copy the main lane's entry thresholds for the preset lanes.
    pub fn sync_momentum(&mut self, observation: &Observation, entry: &Entry, min_market_cap_sol: f64) {
        self.momentum_ref = MomentumRef { observation: observation.clone(), entry: entry.clone(), min_market_cap_sol };
    }

    /// The lanes that live off a meta.
    pub fn is_meta_lane(&self, style: &str) -> bool {
        let base = style.strip_prefix("shadow-").unwrap_or(style);
        base == self.meta_beta.style || base == self.meta_runner_dip.style
    }
}

/// Percent exits shared by the generic added lanes: one take-profit step, a trail on the rest, a stop, a time stop.
#[allow(clippy::too_many_arguments)]
fn percent_exits(e: &mut Exits, max_hold: u32, stop_pct: f64, tp_pct: f64, tp_sell_pct: f64, trail_pct: f64, time_stop_secs: u32, time_stop_min_pct: f64) {
    e.max_hold_seconds = max_hold;
    e.hard_stop_pct = stop_pct;
    e.tranches = vec![Tranche { at_pct: tp_pct, sell_pct: tp_sell_pct }];
    e.trailing_stop_pct = trail_pct;
    e.stall_exit.from_seconds = time_stop_secs;
    e.stall_exit.to_seconds = 1_000_000;
    e.stall_exit.min_pct = time_stop_min_pct;
}

impl Strategies {
    pub fn styles(&self) -> Vec<String> {
        let mut v = vec![self.grad_confirm.style.clone(), self.early_crowd.style.clone(), self.breakout.style.clone(), self.second_wave.style.clone()];
        v.extend(self.extra_lanes().into_iter().map(|l| l.style));
        v
    }

    /// The added lanes (second batch), in display order.
    pub fn extra_lanes(&self) -> Vec<ExtraLane> {
        let x = |style: &str, enabled: bool, max_hold_seconds: u32, max_open: u32, size_sol: f64| ExtraLane { style: style.into(), enabled, max_hold_seconds, max_open, size_sol };
        let (a, ac) = (&self.attention_early, &self.attention_early_clean);
        vec![
            x(&self.sweep_reclaim.style, self.sweep_reclaim.enabled, self.sweep_reclaim.max_hold_seconds, self.sweep_reclaim.max_open, self.sweep_reclaim.size_sol),
            x(&self.bos_fvg.style, self.bos_fvg.enabled, self.bos_fvg.max_hold_seconds, self.bos_fvg.max_open, self.bos_fvg.size_sol),
            x(&self.proof_momentum.style, self.proof_momentum.enabled, self.proof_momentum.max_hold_seconds, self.proof_momentum.max_open, self.proof_momentum.size_sol),
            x(&self.dip_reclaim.style, self.dip_reclaim.enabled, self.dip_reclaim.max_hold_seconds, self.dip_reclaim.max_open, self.dip_reclaim.size_sol),
            x(&a.style, a.enabled, a.max_hold_seconds, a.max_open, a.size_sol),
            x(&ac.style, ac.enabled, a.max_hold_seconds, ac.max_open, ac.size_sol),
            x(&self.quick_scalp.style, self.quick_scalp.enabled, self.quick_scalp.max_hold_seconds, self.quick_scalp.max_open, self.quick_scalp.size_sol),
            x(&self.setuh_dip.style, self.setuh_dip.enabled, self.setuh_dip.max_hold_seconds, self.setuh_dip.max_open, self.setuh_dip.size_sol),
            x(&self.monty_dip_entry.style, self.monty_dip_entry.enabled, self.monty_dip_entry.max_hold_seconds, self.monty_dip_entry.max_open, self.monty_dip_entry.size_sol),
            x(&self.monty_dip_entry_3x.style, self.monty_dip_entry_3x.enabled, self.monty_dip_entry_3x.max_hold_seconds, self.monty_dip_entry_3x.max_open, self.monty_dip_entry_3x.size_sol),
            x(&self.meta_beta.style, self.meta_beta.enabled, self.meta_beta.max_hold_seconds, self.meta_beta.max_open, self.meta_beta.size_sol),
            x(&self.meta_runner_dip.style, self.meta_runner_dip.enabled, self.meta_runner_dip.max_hold_seconds, self.meta_runner_dip.max_open, self.meta_runner_dip.size_sol),
            x(&self.x_thesis.style, self.x_thesis.enabled, self.x_thesis.max_hold_seconds, self.x_thesis.max_open, self.x_thesis.size_sol),
            x(&self.setuh_preset_momentum.style, self.setuh_preset_momentum.enabled, self.setuh_preset_momentum.max_hold_seconds, self.setuh_preset_momentum.max_open, self.setuh_preset_momentum.size_sol),
            x(&self.tjr_preset_momentum.style, self.tjr_preset_momentum.enabled, self.tjr_preset_momentum.max_hold_seconds, self.tjr_preset_momentum.max_open, self.tjr_preset_momentum.size_sol),
            x(&self.random_control.style, self.random_control.enabled, STANDARD_HOLD_SECS, self.random_control.max_open, self.random_control.size_sol),
        ]
    }

    /// Is this the random-entry control lane?
    pub fn is_control(&self, style: &str) -> bool {
        style == self.random_control.style
    }

    pub fn extra_lane(&self, style: &str) -> Option<ExtraLane> {
        self.extra_lanes().into_iter().find(|l| l.style == style)
    }

    /// The four adapted lanes that obey the cost-versus-R rule.
    pub fn uses_cost_rule(&self, style: &str) -> bool {
        self.max_cost_pct_of_r > 0.0 && [&self.sweep_reclaim.style, &self.bos_fvg.style, &self.proof_momentum.style, &self.dip_reclaim.style].iter().any(|s| s.as_str() == style)
    }

    /// Fixed trade size of an added lane (a test lane uses its lane's size).
    pub fn fixed_size_for(&self, style: &str) -> Option<f64> {
        let base = style.strip_prefix("shadow-").unwrap_or(style);
        self.extra_lane(base).map(|l| l.size_sol)
    }

    /// Momentum-type lanes the "skip near graduation" experiment applies to: everything except graduation confirm and the deep sprint.
    pub fn near_graduation_applies(&self, style: &str, sprint_style: &str) -> bool {
        let base = style.strip_prefix("shadow-").unwrap_or(style);
        base != self.grad_confirm.style && base != sprint_style && !self.is_control(base)
    }

    /// Lanes switched on in the shipped config (the live switches in the app can still turn one off).
    pub fn enabled_styles(&self) -> Vec<String> {
        let mut v = vec![];
        for (on, s) in [(self.grad_confirm.enabled, &self.grad_confirm.style), (self.early_crowd.enabled, &self.early_crowd.style), (self.breakout.enabled, &self.breakout.style), (self.second_wave.enabled, &self.second_wave.style)] {
            if on {
                v.push(s.clone());
            }
        }
        v.extend(self.extra_lanes().into_iter().filter(|l| l.enabled).map(|l| l.style));
        v
    }

    pub fn max_hold_for(&self, style: &str) -> Option<u32> {
        if style == self.grad_confirm.style {
            Some(self.grad_confirm.max_hold_seconds)
        } else if style == self.early_crowd.style {
            Some(self.early_crowd.max_hold_seconds)
        } else if style == self.breakout.style {
            Some(self.breakout.max_hold_seconds)
        } else if style == self.second_wave.style {
            Some(self.second_wave.max_hold_seconds)
        } else {
            self.extra_lane(style).map(|l| l.max_hold_seconds)
        }
    }

    pub fn max_open_for(&self, style: &str) -> usize {
        (if style == self.grad_confirm.style {
            self.grad_confirm.max_open
        } else if style == self.early_crowd.style {
            self.early_crowd.max_open
        } else if style == self.breakout.style {
            self.breakout.max_open
        } else if let Some(l) = self.extra_lane(style) {
            l.max_open
        } else {
            self.second_wave.max_open
        }) as usize
    }

    /// The config a strategy lane runs on: the shipped config with the lane's own exits. Everything that protects against insiders
    /// stays on (dev sell, whale sell, cabal dump, slow rug, migration, the sell at 90% of graduation). Only exits change here.
    pub fn lane_config(&self, style: &str, base: &Config) -> Option<Config> {
        let mut c = base.clone();
        let e = &mut c.exits;
        // start from "everything off", then switch on what the lane uses
        e.tranches = vec![];
        e.trailing_stop_pct = 100.0;
        e.soft_stop_pct = -100.0;
        e.hard_stop_pct = -100.0;
        e.sell_below_average_entry = false;
        e.stall_exit.from_seconds = 1_000_000;
        e.stall_exit.to_seconds = 1_000_001;
        e.bleeder_exit.after_seconds = 1_000_000;
        e.volume_taper.last_below_baseline_pct = 0.0;
        e.momentum_death.min_buys_per_minute = 0.0;
        e.reserve_stops = None;
        e.ladder_trails = vec![];
        if self.is_control(style) {
            e.max_hold_seconds = STANDARD_HOLD_SECS;
            e.hard_stop_pct = STANDARD_STOP_PCT;
            e.tranches = vec![Tranche { at_pct: STANDARD_TP_PCT, sell_pct: 100.0 }];
        } else if style == self.grad_confirm.style {
            let g = &self.grad_confirm;
            e.max_hold_seconds = g.max_hold_seconds;
            // "progress" is real SOL / 85, so N points of progress are N * 0.85 SOL
            e.reserve_stops = Some(ReserveStops { below_entry_sol: g.stop_drop_pts / 100.0 * crate::curve::GRADUATION_REAL_SOL, below_peak_sol: 10_000.0 });
            // a graduating curve gives SOL back on the way up (up to 32 SOL in the research), so a single big sell is not an exit signal here
            e.whale_sell_pct_of_curve = 1000.0;
        } else if style == self.early_crowd.style {
            let x = &self.early_crowd;
            e.max_hold_seconds = x.max_hold_seconds;
            e.hard_stop_pct = x.stop_pct;
            e.ladder_trails = x.ladder.clone();
        } else if style == self.breakout.style {
            let b = &self.breakout;
            e.max_hold_seconds = b.max_hold_seconds;
            e.hard_stop_pct = b.stop_pct;
            e.trailing_stop_pct = b.trail_pct;
        } else if style == self.second_wave.style {
            let w = &self.second_wave;
            e.max_hold_seconds = w.max_hold_seconds;
            e.hard_stop_pct = w.stop_pct;
            e.tranches = vec![Tranche { at_pct: w.tp1_pct, sell_pct: w.tp1_sell_pct }];
            e.trailing_stop_pct = w.trail_pct;
        } else if style == self.sweep_reclaim.style {
            // the stop and the 2R target are structural (a plan stored on the position), so only the time stop is set here
            e.max_hold_seconds = self.sweep_reclaim.max_hold_seconds;
        } else if style == self.bos_fvg.style {
            e.max_hold_seconds = self.bos_fvg.max_hold_seconds;
        } else if style == self.proof_momentum.style {
            let p = &self.proof_momentum;
            percent_exits(e, p.max_hold_seconds, p.stop_pct, p.tp1_pct, p.tp1_sell_pct, p.trail_pct, p.time_stop_secs, p.time_stop_min_pct);
        } else if style == self.dip_reclaim.style {
            let p = &self.dip_reclaim;
            percent_exits(e, p.max_hold_seconds, p.stop_pct, p.tp1_pct, p.tp1_sell_pct, p.trail_pct, p.time_stop_secs, p.time_stop_min_pct);
        } else if style == self.attention_early.style || style == self.attention_early_clean.style {
            let p = &self.attention_early;
            percent_exits(e, p.max_hold_seconds, p.stop_pct, p.tp1_pct, p.tp1_sell_pct, p.trail_pct, p.time_stop_secs, p.time_stop_min_pct);
        } else if style == self.setuh_dip.style {
            let p = &self.setuh_dip;
            percent_exits(e, p.max_hold_seconds, p.stop_pct, p.tp1_pct, p.tp1_sell_pct, p.trail_pct, 1_000_000, 0.0);
        } else if style == self.monty_dip_entry.style || style == self.monty_dip_entry_3x.style {
            let p = if style == self.monty_dip_entry.style { &self.monty_dip_entry } else { &self.monty_dip_entry_3x };
            percent_exits(e, p.max_hold_seconds, p.stop_pct, p.tp1_pct, p.tp1_sell_pct, p.trail_pct, 1_000_000, 0.0);
        } else if style == self.quick_scalp.style {
            let p = &self.quick_scalp;
            percent_exits(e, p.max_hold_seconds, p.stop_pct, p.tp_pct, 100.0, 100.0, p.time_stop_secs, p.time_stop_min_pct);
        } else if style == self.meta_beta.style {
            let p = &self.meta_beta;
            percent_exits(e, p.max_hold_seconds, p.stop_pct, p.tp1_pct, p.tp1_sell_pct, p.trail_pct, 1_000_000, 0.0);
        } else if style == self.meta_runner_dip.style {
            let p = &self.meta_runner_dip;
            percent_exits(e, p.max_hold_seconds, p.stop_pct, p.tp1_pct, p.tp1_sell_pct, p.trail_pct, 1_000_000, 0.0);
        } else if style == self.x_thesis.style {
            let p = &self.x_thesis;
            percent_exits(e, p.max_hold_seconds, p.stop_pct, p.tp1_pct, p.tp1_sell_pct, p.trail_pct, 1_000_000, 0.0);
        } else if style == self.setuh_preset_momentum.style || style == self.tjr_preset_momentum.style {
            // the existing momentum exits, untouched: only the entry is behind a preset
            return Some(base.clone());
        } else {
            return None;
        }
        Some(c)
    }

    pub fn validate(&self) -> Result<(), String> {
        let g = &self.grad_confirm;
        if !(10.0..=89.0).contains(&g.entry_pct) || g.hold_secs == 0 || g.stop_drop_pts <= 0.0 || g.max_hold_seconds == 0 || g.max_open == 0 {
            return Err("strategies.gradConfirm: entryPct must be between 10 and 89, and the hold time, the stop and the limits above 0".into());
        }
        let x = &self.early_crowd;
        if x.decision_secs < 30 || x.min_traders == 0 || x.stop_pct >= 0.0 || x.max_hold_seconds == 0 || x.max_open == 0 || x.ladder.iter().any(|l| l.at_pct <= 0.0 || l.trail_pct <= 0.0 || l.trail_pct >= 100.0) {
            return Err("strategies.earlyCrowd: decisionSecs at least 30, minTraders above 0, a negative stop, ladder steps above 0 with trails under 100".into());
        }
        let b = &self.breakout;
        if b.min_real_sol <= 0.0 || b.min_real_sol >= 0.9 * crate::curve::GRADUATION_REAL_SOL || b.stop_pct >= 0.0 || b.trail_pct <= 0.0 || b.trail_pct >= 100.0 || b.max_hold_seconds == 0 || b.max_open == 0 {
            return Err("strategies.breakout: minRealSol between 0 and 76.5, a negative stop, a trail between 0 and 100".into());
        }
        let w = &self.second_wave;
        if w.min_run_multiple <= 1.0 || !(0.0..100.0).contains(&w.giveback_pct) || w.flow_window_secs == 0 || w.stop_pct >= 0.0 || w.trail_pct <= 0.0 || w.trail_pct >= 100.0 || !(0.0..=100.0).contains(&w.tp1_sell_pct) || w.max_hold_seconds == 0 || w.max_open == 0 {
            return Err("strategies.secondWave: the run multiple must be above 1, the give-back under 100%, a negative stop, a trail between 0 and 100".into());
        }
        let (sr, bf, pm, dr, ae, aq) = (&self.sweep_reclaim, &self.bos_fvg, &self.proof_momentum, &self.dip_reclaim, &self.attention_early, &self.quick_scalp);
        if sr.candle_secs == 0 || sr.swing_lookback < 2 || sr.reclaim_within == 0 || sr.min_sweep_pct < 0.0 || sr.target_r <= 0.0 || sr.max_stop_pct <= 0.0 || sr.size_sol <= 0.0 || sr.max_hold_seconds == 0 || sr.max_open == 0 {
            return Err("strategies.sweepReclaim: candle length, lookback and reclaim window above 0, a positive target and stop limit".into());
        }
        if bf.candle_secs == 0 || bf.bos_lookback < 2 || bf.min_body_mult <= 0.0 || bf.half_at_r <= 0.0 || bf.final_r <= bf.half_at_r || !(0.0..=100.0).contains(&bf.half_sell_pct) || bf.size_sol <= 0.0 || bf.max_hold_seconds == 0 || bf.max_open == 0 {
            return Err("strategies.bosFvg: the final target must be above the half-way target, a sell share between 0 and 100".into());
        }
        for (name, min_p, max_p, stop, trail, size, open) in [("proofMomentum", pm.min_progress_pct, pm.max_progress_pct, pm.stop_pct, pm.trail_pct, pm.size_sol, pm.max_open), ("dipReclaim", dr.min_peak_progress_pct, 100.0, dr.stop_pct, dr.trail_pct, dr.size_sol, dr.max_open), ("attentionEarly", ae.min_progress_pct, ae.max_progress_pct, ae.stop_pct, ae.trail_pct, ae.size_sol, ae.max_open), ("quickScalp", 0.0, aq.max_progress_pct, aq.stop_pct, 50.0, aq.size_sol, aq.max_open)] {
            if min_p >= max_p || stop >= 0.0 || trail <= 0.0 || trail > 100.0 || size <= 0.0 || open == 0 {
                return Err(format!("strategies.{name}: the progress range must be ascending, a negative stop, a trail between 0 and 100, a positive size and at least 1 position"));
            }
        }
        let (sd, md) = (&self.setuh_dip, &self.monty_dip_entry);
        if sd.min_dip_pct <= 0.0 || sd.max_dip_pct <= sd.min_dip_pct || sd.stop_pct >= 0.0 || sd.trail_pct <= 0.0 || sd.trail_pct >= 100.0 || sd.size_sol <= 0.0 || sd.max_open == 0 || sd.min_ath_mult <= 1.0 {
            return Err("strategies.setuhDip: the dip range must be ascending and above 0, a negative stop, a trail between 0 and 100, an all-time high above 1x".into());
        }
        for m in [md, &self.monty_dip_entry_3x] {
            if m.min_pullback_pct <= 0.0 || m.max_pullback_pct <= m.min_pullback_pct || m.stop_pct >= 0.0 || m.trail_pct <= 0.0 || m.trail_pct >= 100.0 || m.size_sol <= 0.0 || m.max_open == 0 || m.window_secs == 0 {
                return Err("strategies.montyDipEntry: the pullback range must be ascending and above 0, a negative stop, a trail between 0 and 100".into());
            }
        }
        if dr.min_pullback_pct <= 0.0 || dr.max_pullback_pct <= dr.min_pullback_pct || self.attention_early_clean.size_sol <= 0.0 || self.attention_early_clean.max_open == 0 {
            return Err("strategies.dipReclaim: the pullback range must be ascending and above 0".into());
        }
        if self.max_cost_pct_of_r < 0.0 || !(0.0..=100.0).contains(&self.skip_near_graduation.at_progress_pct) || self.x_bar.min_samples == 0 || self.x_bar.window < self.x_bar.min_samples {
            return Err("strategies: maxCostPctOfR cannot be negative, the near-graduation line is 0 to 100, and the X bar needs a window of at least minSamples".into());
        }
        let (mb, mr) = (&self.meta_beta, &self.meta_runner_dip);
        if mb.max_runner_mcap_pct <= 0.0 || mb.max_runner_mcap_pct > 100.0 || mb.stop_pct >= 0.0 || mb.trail_pct <= 0.0 || mb.trail_pct >= 100.0 || mb.size_sol <= 0.0 || mb.max_open == 0 || mb.runner_drop_exit_pct <= 0.0 || mb.runner_drop_exit_pct >= 100.0 {
            return Err("strategies.metaBeta: the runner share is between 0 and 100, a negative stop, a trail and a runner drop between 0 and 100".into());
        }
        if mr.min_dip_pct <= 0.0 || mr.max_dip_pct <= mr.min_dip_pct || mr.stop_pct >= 0.0 || mr.trail_pct <= 0.0 || mr.trail_pct >= 100.0 || mr.size_sol <= 0.0 || mr.max_open == 0 {
            return Err("strategies.metaRunnerDip: the dip range must be ascending and above 0, a negative stop, a trail between 0 and 100".into());
        }
        if self.meta.min_coins < 2 || self.meta.window_mins == 0 || self.meta.min_volume_sol < 0.0 || self.meta.min_theme_len < 2 {
            return Err("strategies.meta: at least 2 coins, a window above 0, a volume of at least 0".into());
        }
        let xt = &self.x_thesis;
        if xt.entry_window_mins == 0 || xt.min_pullback_pct <= 0.0 || xt.fast_window_secs == 0 || xt.max_move_fast_pct <= 0.0 || xt.max_mcap_sol <= 0.0 || xt.stop_pct >= 0.0 || xt.trail_pct <= 0.0 || xt.trail_pct >= 100.0 || xt.tp1_pct <= 0.0 || !(0.0..=100.0).contains(&xt.tp1_sell_pct) || xt.size_sol <= 0.0 || xt.max_open == 0 || xt.max_hold_seconds == 0 {
            return Err("strategies.xThesis: the entry window, pullback, fast window, move and market cap above 0, a negative stop, a trail between 0 and 100".into());
        }
        for p in [&self.setuh_preset_momentum, &self.tjr_preset_momentum] {
            if p.size_sol <= 0.0 || p.max_open == 0 || p.max_hold_seconds == 0 || !["setuh", "tjr"].contains(&p.preset.as_str()) {
                return Err("strategies presetMomentum: the preset is setuh or tjr, a positive size and at least 1 position".into());
            }
        }
        if !(0.0..=100.0).contains(&self.presets.final_stretch_from_pct) || self.structure.candle_secs == 0 || self.recheck.every_secs == 0 || !(0.0..=100.0).contains(&self.recheck.below_pct_of_threshold) || !(0.0..=1.0).contains(&self.recheck.sell_fraction) {
            return Err("strategies: presets.finalStretchFromPct 0 to 100, structure.candleSecs above 0, recheck.everySecs above 0, belowPctOfThreshold 0 to 100, sellFraction 0 to 1".into());
        }
        for (lane, o) in &self.lane_options {
            if let Some(p) = &o.preset {
                if !["none", "setuh", "tjr"].contains(&p.as_str()) {
                    return Err(format!("strategies.laneOptions.{lane}.preset must be none, setuh or tjr"));
                }
            }
        }
        let reserved = ["momentum", "dip-40pct", "deep-sprint", "shadow"];
        let mine = self.styles();
        for (i, s) in mine.iter().enumerate() {
            if s.is_empty() || reserved.contains(&s.as_str()) || mine.iter().skip(i + 1).any(|o| o == s) {
                return Err("strategies: every lane needs its own name".into());
            }
        }
        if self.watch_max_minutes < 5 || self.watch_max_minutes > 60 || self.idle_drop_minutes == 0 {
            return Err("strategies.watchMaxMinutes must be between 5 and 60 and idleDropMinutes above 0".into());
        }
        if self.lab.delays_ms.is_empty() || self.lab.delays_ms.len() > 4 || self.lab.delays_ms.iter().any(|d| *d < 0 || *d > 30_000) || self.lab.min_trades < 5 {
            return Err("strategies.lab: 1 to 4 delays between 0 and 30000 ms, and at least 5 trades for a verdict".into());
        }
        if !(0.0..=90.0).contains(&self.lab.buy_fail_pct) || !(0.0..=90.0).contains(&self.lab.sell_fail_pct) || self.auto_pause.min_trades < 10 {
            return Err("strategies: fail rates between 0 and 90%, and the auto-pause needs at least 10 trades".into());
        }
        self.allocator.check()?;
        Ok(())
    }
}

/// X Monitor settings. Every number is a starting guess from research (SPEC 4e) with no tested backing; the journal logs
/// every component so the weights can be tuned once there are enough paper trades.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct XMonitor {
    pub weights: XWeights,
    /// Points added to the token score per community point (0.15 means a community score of 100 adds 15).
    pub points_factor: f64,
    /// Never more than this many points, and never above 15 (checked at start): X alone can not buy.
    pub max_points: f64,
    /// Block when this share of the sampled replies looks like bots.
    pub block_bot_reply_pct: f64,
    /// Smallest reply sample that counts for the bot test and the reply score.
    pub min_reply_sample: u32,
    /// Block when this coin is later than this among coins linking the same tweet or community.
    pub max_clone_rank: u32,
    /// Block when more than this many coins link the same tweet or community.
    pub max_clones: u32,
    /// How far back counts as "the same story" for copy ranking (hours).
    pub clone_window_hours: u32,
    /// A tweet author with at least this many followers is a big account (the tweet must then name the coin).
    pub big_account_followers: u64,
    /// One smart follower with this many followers counts as a top-tier KOL.
    pub top_tier_followers: u64,
    /// Several coins from the same tweet or author within the window make a trending narrative.
    pub trend_min_coins: u32,
    pub trend_window_minutes: u32,
    /// X data older than this is stale: it counts as unknown, never as a pass.
    pub max_age_minutes: u32,
    /// A queued X job that has not started after this long is dropped as stale.
    pub job_wait_secs: u32,
    /// Block a coin that has no X link at all (default off: no link just means no X points).
    pub block_when_no_x_link: bool,
    pub pacing: XPacing,
    /// Followed X accounts as a thesis and narrative source (SPEC 4e-2). NOT copy trading.
    pub follow: XFollow,
}

/// Followed accounts (SPEC 4e-2). Every number is a starting guess with no measured backing.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct XFollow {
    pub enabled: bool,
    /// The share of the hourly page budget the followed accounts may use (hard cap 60 so coin checks keep at least 40%).
    pub share_pct: u32,
    /// Each account is read at most this often (hard floor 10 minutes).
    pub min_poll_mins: u32,
    pub max_accounts: u32,
    /// A post older than this when we first see it is read but never becomes a signal.
    pub max_post_age_mins: u32,
    /// Points a signal from an account without a record adds, and the most any coin can get (hard cap 6).
    pub boost_base: f64,
    pub boost_max: f64,
    /// A theme signal gives this share of the coin points to every coin of the matching meta.
    pub theme_boost_share: f64,
    /// How long a signal's coin is followed to judge the account, and what counts as a hit or a miss (percent).
    pub outcome_mins: u32,
    pub hit_pct: f64,
    pub miss_pct: f64,
    /// An account below `muteBelowHitPct` hit rate after this many judged signals is muted automatically.
    pub mute_min_signals: u32,
    pub mute_below_hit_pct: f64,
    /// An account with at least this many judged signals and this hit rate (and a positive average) earns the top boost.
    pub good_min_signals: u32,
    pub good_hit_pct: f64,
    /// KOL exit-liquidity guard: skip a coin that rose more than this in the minutes before the post, or when a holder of at least
    /// `bigSellPctSupply` of the supply sold after it.
    pub pre_rise_pct: f64,
    pub pre_rise_mins: u32,
    pub big_sell_pct_supply: f64,
    /// Auto-discover: an account is suggested when at least `suggestMinCoins` coins linked its posts and `suggestMinWinners` of them
    /// reached `suggestWinnerRealSol` SOL in the curve.
    pub suggest_min_coins: u32,
    pub suggest_min_winners: u32,
    pub suggest_winner_real_sol: f64,
}

impl Default for XFollow {
    fn default() -> Self {
        XFollow { enabled: true, share_pct: 40, min_poll_mins: 10, max_accounts: 30, max_post_age_mins: 30, boost_base: 3.0, boost_max: 6.0, theme_boost_share: 0.5, outcome_mins: 30, hit_pct: 50.0, miss_pct: 50.0, mute_min_signals: 15, mute_below_hit_pct: 30.0, good_min_signals: 10, good_hit_pct: 50.0, pre_rise_pct: 50.0, pre_rise_mins: 5, big_sell_pct_supply: 1.0, suggest_min_coins: 3, suggest_min_winners: 2, suggest_winner_real_sol: 50.0 }
    }
}

impl XFollow {
    pub fn validate(&self) -> Result<(), String> {
        if self.share_pct > 60 || self.min_poll_mins < 10 || self.max_accounts == 0 || self.max_accounts > 50 {
            return Err("xMonitor.follow: sharePct cannot be above 60, minPollMins cannot be below 10, maxAccounts is 1 to 50".into());
        }
        if !(0.0..=6.0).contains(&self.boost_max) || !(0.0..=self.boost_max).contains(&self.boost_base) || !(0.0..=1.0).contains(&self.theme_boost_share) {
            return Err("xMonitor.follow: the boost can never be above 6 points (boostBase at most boostMax)".into());
        }
        if self.outcome_mins == 0 || self.hit_pct <= 0.0 || self.miss_pct <= 0.0 || self.mute_min_signals < 5 || !(0.0..=100.0).contains(&self.mute_below_hit_pct) || self.good_min_signals == 0 {
            return Err("xMonitor.follow: outcome window, hit and miss sizes above 0 and at least 5 signals before a mute".into());
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct XWeights {
    pub kol: f64,
    pub engagement: f64,
    pub replies: f64,
    pub growth: f64,
    pub integrity: f64,
    pub community: f64,
    pub narrative: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct XPacing {
    pub min_gap_secs: u32,
    pub max_gap_secs: u32,
    pub max_loads_per_hour: u32,
    pub cache_minutes: u32,
}

impl Default for XWeights {
    fn default() -> Self {
        XWeights { kol: 30.0, engagement: 20.0, replies: 10.0, growth: 10.0, integrity: 10.0, community: 10.0, narrative: 10.0 }
    }
}

impl Default for XPacing {
    fn default() -> Self {
        XPacing { min_gap_secs: 8, max_gap_secs: 15, max_loads_per_hour: 120, cache_minutes: 30 }
    }
}

impl Default for XMonitor {
    fn default() -> Self {
        XMonitor {
            weights: XWeights::default(),
            points_factor: 0.15,
            max_points: 15.0,
            block_bot_reply_pct: 30.0,
            min_reply_sample: 8,
            max_clone_rank: 5,
            max_clones: 10,
            clone_window_hours: 24,
            big_account_followers: 50_000,
            top_tier_followers: 200_000,
            trend_min_coins: 3,
            trend_window_minutes: 60,
            max_age_minutes: 30,
            job_wait_secs: 120,
            block_when_no_x_link: false,
            pacing: XPacing::default(),
            follow: XFollow::default(),
        }
    }
}

/// The learning journal and the review loop (see learning.rs). The hard limits (10 trades minimum,
/// 20% change cap, never touching Scam Shield, trade size or loss limits) are not settings.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Learning {
    pub enabled: bool,
    pub review_every_trades: u32,
    pub shadow_trades: u32,
    pub min_sample: u32,
    pub min_win_rate_gap_pts: f64,
    /// A change is only applied if its test lane made at least this many trades (the holdout) AND their mean return is above 0
    /// AND the lower end of the 95% bootstrap range of that mean is above 0.
    #[serde(default = "default_promotion_min_trades")]
    pub promotion_min_trades: u32,
    #[serde(default = "default_bootstrap_resamples")]
    pub bootstrap_resamples: u32,
    /// Review trigger for every lane except momentum: a review after every N closed trades of THAT lane (low-volume lanes, 20).
    #[serde(default = "default_lane_review_every")]
    pub lane_review_every_trades: u32,
    /// Strategy Lab only: the exit comparison also replays three experimental exit sets (stale cut, decaying trail, volume dry-up).
    /// Off by default (each one is another full replay). They change no lane; they only add rows to the comparison.
    #[serde(default)]
    pub lab_extra_exit_sets: bool,
    /// The paper exploration budget (SPEC 6h) and the soft trades-per-day goal.
    #[serde(default)]
    pub explore: Explore,
}

/// The paper exploration budget: a lane with no trade for `idleHours` may have its most-blocking entry gate loosened one step at a time,
/// inside the same 20% bounds as every other learned change. Never Scam Shield, sizes or loss limits. Paper mode only.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct Explore {
    pub enabled: bool,
    pub idle_hours: u32,
    /// One step moves the gate by this share of its shipped value (the 20% bound allows at most 4 steps).
    pub step_pct: f64,
    /// Another step is taken at most this often while the lane still makes no trade.
    pub step_every_mins: u32,
    /// The soft goal for paper trades per day, all lanes together (the allocator and the exploration lean on it; no limit changes).
    pub target_trades_per_day: u32,
}

impl Default for Explore {
    fn default() -> Self {
        Explore { enabled: true, idle_hours: 6, step_pct: 5.0, step_every_mins: 60, target_trades_per_day: 30 }
    }
}

fn default_lane_review_every() -> u32 {
    20
}

fn default_promotion_min_trades() -> u32 {
    20
}
fn default_bootstrap_resamples() -> u32 {
    4000
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Paper,
    Live,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Paper {
    pub bankroll_sol: f64,
    /// Paper only: take every trade it can (no daily loss limit, no trade count limit, no losing streak halt, no pauses) and track
    /// "exit twins" so each trade also teaches which exit works best. Live mode ignores it.
    #[serde(default = "default_true")]
    pub max_learning: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Feed {
    pub min_market_cap_sol: f64,
    pub launchpads: Vec<String>,
    /// Watch every pump.fun trade on one program-wide subscription (SPEC 4g) instead of one subscription per watched curve.
    /// Off by default: Helius meters WebSocket data (20 credits per MB) and the whole program is far over the free plan.
    #[serde(default)]
    pub all_trades: bool,
    /// Helius credits to stay under in one day (an estimate counted here); the engine slows its node use down to keep to it.
    #[serde(default = "default_helius_budget")]
    pub helius_daily_budget: f64,
}

fn default_helius_budget() -> f64 {
    crate::credits::DEFAULT_DAILY_BUDGET
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Filters {
    pub mint_authority_revoked: bool,
    pub freeze_authority_revoked: bool,
    pub max_creator_holding_pct: f64,
    pub max_insiders_pct: f64,
    pub max_single_holder_pct: f64,
    pub max_top_holders_combined_pct: f64,
    pub exclude_curve_and_pool_accounts: bool,
    pub reject_dev_snipe_first_block: bool,
    pub reject_bundle: bool,
    /// When true, a coin RugCheck cannot report on is blocked (the old behavior). When false (default), the app
    /// falls back to its own on-chain checks and buys at half size (SPEC 11b #29). A RugCheck danger flag always blocks.
    #[serde(default)]
    pub require_rugcheck: bool,
    pub require_community_checks: CommunityChecks,
    /// Graded launch-slot checks (SPEC 7b): count the wallets that bought in the first two slots and how much SOL they could
    /// pull out, and block only above these limits instead of on any first-block buyer.
    #[serde(default)]
    pub graded: GradedShield,
    /// Creator funder-chain reputation (SPEC 7c).
    #[serde(default)]
    pub funder: FunderCfg,
    /// Graded Scam Shield signals from traders' public rules (volume against market cap, holder similarity, funding clusters, one-way launch candle, botted chart, concentration, fees paid).
    #[serde(default)]
    pub signals: SignalCfg,
    /// Wash volume (SPEC 11b #5), the momentum lane's pre-buy: at least this many distinct buyer wallets in the last 60 s ...
    #[serde(default = "default_wash_min_buyers")]
    pub wash_min_buyers_60s: u32,
    /// ... and the three busiest wallets under this share (%) of the trades (the slow lanes use the same share over the coin's whole life).
    #[serde(default = "default_wash_top3_share")]
    pub wash_top3_share_pct: f64,
}

fn default_wash_min_buyers() -> u32 {
    15
}
fn default_wash_top3_share() -> f64 {
    40.0
}

/// Thresholds of the graded signals (`signals.rs`). Every one is a trader's stated rule from a video transcript (credited in the Settings
/// text), not a verified result. Each signal is logged on every coin; only the ones marked block can stop a buy.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct SignalCfg {
    pub enabled: bool,
    /// Spyzer: a coin under `volumeMaxAgeMins` minutes old is blocked when its cumulative volume is under this many times its market cap.
    pub volume_min_ratio: f64,
    pub volume_max_age_mins: u32,
    /// Whether the volume rule may block. Off by default: market cap on a curve is virtual (about 30 SOL at launch), so a coin in its first minutes almost always has less than half of it traded, and blocking would stop nearly every coin. The ratio is logged on every coin either way, so the Lab and the learning loop can count what it would have blocked.
    pub block_volume: bool,
    /// Setuh: among the top holders (not the curve), wallet SOL balances this alike (coefficient of variation under this) are flagged.
    pub similarity_cv: f64,
    pub similarity_top: u32,
    /// ...and blocked when at least this many of them match.
    pub similarity_block_of: u32,
    /// Setuh: top holders first funded within this many minutes of each other are a cluster; blocked when at least `fundingBlockOf` of the top 5.
    pub funding_window_mins: u32,
    pub funding_block_of: u32,
    /// Setuh: price at least this many times its launch price within `onewaySecs` with zero sells is a one-way launch candle (a bundle).
    pub oneway_mult: f64,
    pub oneway_secs: u32,
    /// Spyzer: botted chart. Trade sizes with a coefficient of variation under this are near-identical.
    pub botted_size_cv: f64,
    /// Spyzer: the biggest holder that is not the curve: flag above `top1FlagPct`, block above `top1BlockPct`; the top 10 together likewise.
    pub top1_flag_pct: f64,
    pub top1_block_pct: f64,
    pub top10_flag_pct: f64,
    pub top10_block_pct: f64,
    /// TJR and Insentos (the Axiom "global fees paid" filter): estimated fees paid by all traders (trade volume times the fee rate) of at
    /// least this many SOL, required for a coin at or above `feesRequiredProgressPct` of the curve.
    pub fees_min_sol: f64,
    pub fees_required_progress_pct: f64,
    /// The holder balance and funding checks need extra node calls per holder (up to 3 per holder, cached). They run only for a coin that reaches a lane's decision point, at most 2 calls at once.
    pub holder_rpc_checks: bool,
    /// Spyzer: the market structure signal is read on candles of this many seconds (SPEC 6e).
    pub structure_candle_secs: u32,
}

impl Default for SignalCfg {
    fn default() -> Self {
        SignalCfg { enabled: true, volume_min_ratio: 0.5, volume_max_age_mins: 60, block_volume: false, similarity_cv: 0.15, similarity_top: 5, similarity_block_of: 4, funding_window_mins: 60, funding_block_of: 4, oneway_mult: 2.0, oneway_secs: 20, botted_size_cv: 0.08, top1_flag_pct: 3.5, top1_block_pct: 8.0, top10_flag_pct: 20.0, top10_block_pct: 35.0, fees_min_sol: 1.5, fees_required_progress_pct: 80.0, holder_rpc_checks: true, structure_candle_secs: 15 }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct GradedShield {
    /// Off = the old hard block on any first-block buyer.
    pub enabled: bool,
    /// Block when the wallets that bought in the creation slot or the next one could sell everything for more than this many SOL.
    pub max_launch_slot_pull_sol: f64,
    /// Block when one such wallet alone could pull more than this many SOL.
    pub max_single_wallet_pull_sol: f64,
    /// Block when the launch-slot wallets hold at least this share of the supply.
    pub max_launch_group_supply_pct: f64,
}

impl Default for GradedShield {
    fn default() -> Self {
        GradedShield { enabled: true, max_launch_slot_pull_sol: 16.0, max_single_wallet_pull_sol: 11.0, max_launch_group_supply_pct: 40.0 }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct FunderCfg {
    pub enabled: bool,
    /// A creator "launched coins that died" when it has at least this many launches in our records...
    pub min_launches: u32,
    /// ...and at least this share of them died.
    pub dead_share: f64,
    /// A funder is a serial dead-launcher funder when at least this many OTHER creators it funded are such creators.
    pub min_bad_creators: u32,
    /// A funder that funded more than this many creators is a hub (exchange, faucet): never judged.
    pub hub_creators: u32,
    /// A wallet counts as fresh when its first transaction is less than this many hours old.
    pub fresh_hours: u32,
    /// Time allowed for the lookup. If it runs out the coin is not blocked (the signal is "unknown").
    pub budget_ms: u64,
}

impl Default for FunderCfg {
    fn default() -> Self {
        FunderCfg { enabled: true, min_launches: 2, dead_share: 0.8, min_bad_creators: 2, hub_creators: 25, fresh_hours: 48, budget_ms: 4000 }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CommunityChecks {
    pub min_social_links: u32,
    pub require_image: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Observation {
    pub min_score: f64,
    pub min_unique_buyers: u32,
    pub min_buy_sell_ratio: f64,
    pub min_price_change_pct: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Entry {
    pub style: String,
    pub min_buy_sell_ratio: f64,
    pub min_unique_buyers30s: u32,
    pub require_rising_volume_slope: bool,
    pub curve_sol_min: f64,
    pub curve_sol_max: f64,
    pub min_holders: u32,
    /// Entry gate: the creator may have sold at most this share of the total supply during the observation window.
    pub max_creator_sold_pct_of_supply: f64,
    /// Entry gate: and must have sold less than this share of their own holding (launch buy plus window buys).
    pub max_creator_sold_pct_of_holding: f64,
    pub min_age_seconds: u32,
    pub paper_variant: PaperVariant,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PaperVariant {
    pub style: String,
    pub min_dip_pct: f64,
    pub max_dip_pct: f64,
    pub confirm_volume_expanding: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Tranche {
    pub at_pct: f64,
    pub sell_pct: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StallExit {
    pub from_seconds: u32,
    pub to_seconds: u32,
    pub min_pct: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BleederExit {
    pub after_seconds: u32,
    pub below_pct: f64,
    pub peak_never_above_pct: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VolumeTaper {
    pub window_seconds: u32,
    pub declining_windows: u32,
    pub last_below_baseline_pct: f64,
    pub sell_pct: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MomentumDeath {
    pub after_hold_seconds: u32,
    pub lookback_seconds: u32,
    pub min_buys_per_minute: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Exits {
    pub tranches: Vec<Tranche>,
    pub trailing_stop_pct: f64,
    pub soft_stop_pct: f64,
    pub soft_stop_recovery_seconds: u32,
    pub hard_stop_pct: f64,
    pub sell_below_average_entry: bool,
    pub max_hold_seconds: u32,
    pub stall_exit: StallExit,
    pub bleeder_exit: BleederExit,
    pub volume_taper: VolumeTaper,
    pub momentum_death: MomentumDeath,
    pub whale_sell_pct_of_curve: f64,
    pub exit_on_dev_sell: bool,
    pub sell_on_migration: bool,
    pub exit_loop_ms: u32,
    /// Stops measured in SOL of real curve reserve instead of percent of price (used by the deep-curve sprint lane only).
    #[serde(default)]
    pub reserve_stops: Option<ReserveStops>,
    /// Trailing ladder for the whole position (early-crowd lane): once the peak gain reaches `atPct`, the position is sold when the
    /// price falls `trailPct` from its peak. The highest step reached applies. Empty = off.
    #[serde(default)]
    pub ladder_trails: Vec<LadderStep>,
    /// Opt-in research rules, all off (None) in every shipped lane. Only the Strategy Lab's extra exit sets turn them on, in replays.
    /// Sell a position that is still not up enough after a while (stale).
    #[serde(default)]
    pub stale_exit: Option<StaleExit>,
    /// Trailing stop that gets tighter the longer the position is held.
    #[serde(default)]
    pub decay_trail: Option<DecayTrail>,
    /// Sell when buying dries up compared with the buying that was going on when we entered.
    #[serde(default)]
    pub volume_dry: Option<VolumeDry>,
}

/// Sell everything when the position has been held `afterSeconds` and is still under `belowPct` (percent of the entry price).
/// Idea from public sniper guides (for example "held 5 minutes with under 10% gain"): ANECDOTAL, no study behind the numbers.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StaleExit {
    pub after_seconds: u32,
    pub below_pct: f64,
}

/// The allowed fall from the peak goes from `startPct` at entry linearly to `endPct` after `overSeconds` and stays there.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DecayTrail {
    pub start_pct: f64,
    pub end_pct: f64,
    pub over_seconds: u32,
}

/// After `minHoldSeconds`, sell everything when the buy volume (SOL) of the last `windowSeconds` is under `belowPct` percent of the buy
/// volume of the same-length window just before entry. Reads the absence of trades, so it only runs with the feed connected the whole window.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VolumeDry {
    pub window_seconds: u32,
    pub min_hold_seconds: u32,
    pub below_pct: f64,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LadderStep {
    pub at_pct: f64,
    pub trail_pct: f64,
}

/// Sell everything when the real SOL reserve of the curve falls `below_entry_sol` under its value at entry, or `below_peak_sol`
/// under the highest value seen since entry. The research found graduating curves gave back up to 32 SOL on the way, so tighter
/// stops sold winners early (UNVERIFIED, one small replay).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReserveStops {
    pub below_entry_sol: f64,
    pub below_peak_sol: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Fees {
    pub model_pump_fun_pct_per_side: f64,
    /// Part of `model_pump_fun_pct_per_side` that goes to the token creator (the rest is the protocol fee).
    pub pump_fun_creator_pct_per_side: f64,
    pub pump_portal_pct_per_side: f64,
    pub priority_micro_lamports: u64,
    pub compute_units: u64,
    pub pump_portal_priority_fee_sol: f64,
    pub pump_portal_priority_fee_cap_sol: f64,
    /// Jito bundle tip per transaction. 0 = not used (PumpPortal local trades land with the priority fee only).
    pub jito_tip_sol: f64,
    /// Block 0 tax read from the pump Global account (basis points, 0 today). Extra protocol fee for non-creators who trade in
    /// the coin's creation slot. Set by the engine at start, not by hand. No lane trades in the creation slot today.
    #[serde(default)]
    pub block0_tax_bps: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PaperFill {
    pub buy_fail_pct: f64,
    pub sell_fail_pct: f64,
    pub delay_ms_min: u32,
    pub delay_ms_max: u32,
    pub slippage_cap_pct: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Risk {
    pub max_pct_bankroll_per_trade: f64,
    pub min_trade_sol: f64,
    pub max_trade_sol: f64,
    pub max_open_positions: u32,
    pub max_total_exposure_pct: f64,
    pub daily_loss_limit_pct: f64,
    /// Switch for the daily loss halt only. Off: no lane halts on the day's loss. The kill switch, stops, size caps,
    /// open-position limits and the losing-streak stop are not touched. Live mode reads this same flag.
    #[serde(default = "default_true")]
    pub daily_loss_limit_enabled: bool,
    pub consecutive_loss_stop: u32,
    pub reduce_size_after_wins: u32,
    pub cooldown_seconds_per_token: u32,
    pub live_min_sol_reserve: f64,
}

fn default_true() -> bool {
    true
}

impl Config {
    pub fn from_json(s: &str) -> Result<Config, String> {
        let mut c: Config = serde_json::from_str(s).map_err(|e| format!("config.json is not valid: {e}"))?;
        c.strategies.sync_momentum(&c.observation, &c.entry, c.feed.min_market_cap_sol);
        c.validate()?;
        Ok(c)
    }

    pub fn load(path: &std::path::Path) -> Result<Config, String> {
        let s = std::fs::read_to_string(path)
            .map_err(|e| format!("could not read {}: {e}", path.display()))?;
        Config::from_json(&s)
    }

    /// Sanity checks. Plain-language messages.
    pub fn validate(&self) -> Result<(), String> {
        if self.paper.bankroll_sol <= 0.0 {
            return Err("paper.bankrollSol must be above 0".into());
        }
        let m = &self.market_mode;
        if m.interval_secs < 30 || !(0.0..=1.0).contains(&m.cold_size_mult) || m.cold_size_mult <= 0.0 || !(0.0..=1.0).contains(&m.cold_open_mult) || m.cold_open_mult <= 0.0 || m.hot_points <= 0.0 || m.cold_points <= 0.0 || m.recent_hours == 0 || m.baseline_days == 0 || m.win_rate_hours == 0 {
            return Err("marketMode: the interval is at least 30 s, the Cold size and open multipliers are above 0 and at most 1 (it can only reduce risk), the point lines are above 0, the windows above 0".into());
        }
        self.validate_6g()?;
        if self.filters.wash_min_buyers_60s == 0 || !(1.0..=100.0).contains(&self.filters.wash_top3_share_pct) {
            return Err("filters: washMinBuyers60s must be at least 1 and washTop3SharePct between 1 and 100".into());
        }
        self.learning_mode.check()?;
        let s = &self.slicing;
        if s.trigger_impact_pct <= 0.0 || s.chunk_impact_pct <= 0.0 || s.chunk_impact_pct > s.trigger_impact_pct || s.max_chunks < 2 || s.gap_secs_min > s.gap_secs_max {
            return Err("slicing: the piece impact must be above 0 and not above the trigger, at least 2 pieces, the gap range ascending".into());
        }
        if self.fees.pump_fun_creator_pct_per_side < 0.0 || self.fees.pump_fun_creator_pct_per_side > self.fees.model_pump_fun_pct_per_side {
            return Err("fees.pumpFunCreatorPctPerSide must be between 0 and fees.modelPumpFunPctPerSide".into());
        }
        if self.risk.min_trade_sol > self.risk.max_trade_sol {
            return Err("risk.minTradeSol cannot be above risk.maxTradeSol".into());
        }
        if self.exits.hard_stop_pct >= 0.0 || self.exits.soft_stop_pct >= 0.0 {
            return Err("stop levels must be negative numbers".into());
        }
        if self.exits.hard_stop_pct > self.exits.soft_stop_pct {
            return Err("exits.hardStopPct must be at or below exits.softStopPct".into());
        }
        if self.exits.tranches.is_empty() {
            return Err("exits.tranches needs at least one step".into());
        }
        let total: f64 = self.exits.tranches.iter().map(|t| t.sell_pct).sum();
        if total > 100.0 {
            return Err("exits.tranches sell more than 100% in total".into());
        }
        if self.exits.max_hold_seconds == 0 {
            return Err("exits.maxHoldSeconds must be above 0".into());
        }
        if self.entry.curve_sol_min > self.entry.curve_sol_max {
            return Err("entry.curveSolMin cannot be above entry.curveSolMax".into());
        }
        if self.paper_fill.delay_ms_min > self.paper_fill.delay_ms_max {
            return Err("paperFill.delayMsMin cannot be above delayMsMax".into());
        }
        if self.learning.review_every_trades == 0 || self.learning.shadow_trades == 0 {
            return Err("learning.reviewEveryTrades and learning.shadowTrades must be above 0".into());
        }
        if self.learning.min_sample < 10 {
            return Err("learning.minSample cannot be below 10 trades".into());
        }
        if self.learning.promotion_min_trades < 10 {
            return Err("learning.promotionMinTrades cannot be below 10 trades".into());
        }
        if self.learning.bootstrap_resamples < 200 {
            return Err("learning.bootstrapResamples cannot be below 200".into());
        }
        if self.learning.min_win_rate_gap_pts < 20.0 {
            return Err("learning.minWinRateGapPts cannot be below 20 points".into());
        }
        let w = &self.x_monitor.weights;
        let ws = [w.kol, w.engagement, w.replies, w.growth, w.integrity, w.community, w.narrative];
        if ws.iter().any(|x| !x.is_finite() || *x < 0.0) || ws.iter().sum::<f64>() <= 0.0 {
            return Err("xMonitor.weights must be zero or above, and not all zero".into());
        }
        if !(0.0..=15.0).contains(&self.x_monitor.max_points) || !(0.0..=0.15).contains(&self.x_monitor.points_factor) {
            return Err("xMonitor.maxPoints cannot be above 15 and xMonitor.pointsFactor cannot be above 0.15: X alone must never be able to buy".into());
        }
        let p = &self.x_monitor.pacing;
        if p.min_gap_secs < 5 || p.max_gap_secs < p.min_gap_secs || p.max_loads_per_hour == 0 || p.max_loads_per_hour > 200 {
            return Err("xMonitor.pacing: gaps must be at least 5 s (max not below min) and loads per hour between 1 and 200".into());
        }
        self.x_monitor.follow.validate()?;
        let sp = &self.sprint;
        if sp.real_sol_min >= sp.real_sol_max || sp.min_age_slots >= sp.max_age_slots || sp.real_sol_max >= 0.9 * crate::curve::GRADUATION_REAL_SOL {
            return Err("sprint: the SOL range and the age range must be from low to high, and the top of the range must stay under 90% of graduation (76.5 SOL)".into());
        }
        if sp.stop_below_entry_sol <= 0.0 || sp.stop_below_peak_sol <= 0.0 || sp.max_open == 0 || sp.max_hold_seconds == 0 {
            return Err("sprint: the stops, the open limit and the hold time must be above 0".into());
        }
        if self.filters.graded.max_launch_slot_pull_sol < 0.0 || self.filters.graded.max_single_wallet_pull_sol < 0.0 || !(0.0..=100.0).contains(&self.filters.graded.max_launch_group_supply_pct) {
            return Err("filters.graded: limits cannot be negative and the supply share is a percent from 0 to 100".into());
        }
        self.strategies.validate()?;
        const STYLES: [&str; 5] = ["momentum", "snipe", "confirmation", "dip-40pct", "graduation-dip"];
        if !STYLES.contains(&self.entry.style.as_str()) {
            return Err(format!("entry.style must be one of {STYLES:?}"));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONFIG: &str = include_str!("../../config.json");

    #[test]
    fn shipped_config_parses_and_validates() {
        let c = Config::from_json(CONFIG).expect("config.json should parse");
        assert_eq!(c.mode, Mode::Paper);
        assert_eq!(c.paper.bankroll_sol, 10.0);
        assert_eq!(c.exits.tranches.len(), 3);
        assert_eq!(c.exits.max_hold_seconds, 300);
        assert_eq!(c.exits.hard_stop_pct, -15.0);
        assert_eq!(c.entry.style, "momentum");
    }

    #[test]
    fn the_new_sections_have_the_researched_defaults_and_old_configs_without_them_still_load() {
        let c = Config::from_json(CONFIG).unwrap();
        assert_eq!((c.sprint.real_sol_min, c.sprint.real_sol_max, c.sprint.min_age_slots, c.sprint.max_age_slots, c.sprint.min_buyers), (39.0, 60.0, 40, 120, 30));
        assert_eq!((c.sprint.max_launch_slot_pull_sol, c.sprint.max_single_wallet_pull_sol, c.sprint.stop_below_entry_sol, c.sprint.stop_below_peak_sol), (16.0, 11.0, 20.0, 40.0));
        assert_eq!((c.filters.graded.max_launch_slot_pull_sol, c.filters.graded.max_single_wallet_pull_sol, c.filters.graded.max_launch_group_supply_pct), (16.0, 11.0, 40.0));
        assert_eq!((c.learning.promotion_min_trades, c.recorder.retention_days), (20, 14));
        // a config written before these sections existed
        let mut v: serde_json::Value = serde_json::from_str(CONFIG).unwrap();
        for k in ["sprint", "recorder"] {
            v.as_object_mut().unwrap().remove(k);
        }
        v["filters"].as_object_mut().unwrap().remove("graded");
        v["filters"].as_object_mut().unwrap().remove("funder");
        v["fees"].as_object_mut().unwrap().remove("block0TaxBps");
        v["learning"].as_object_mut().unwrap().remove("promotionMinTrades");
        v["learning"].as_object_mut().unwrap().remove("bootstrapResamples");
        let old = Config::from_json(&v.to_string()).unwrap();
        assert_eq!(old.sprint, c.sprint);
        assert_eq!(old.filters.graded, c.filters.graded);
        assert_eq!(old.learning.promotion_min_trades, 20);
    }

    #[test]
    fn nonsense_sprint_and_learning_values_are_refused() {
        let mut c = Config::from_json(CONFIG).unwrap();
        c.sprint.real_sol_max = 80.0; // above 90% of graduation
        assert!(c.validate().is_err());
        let mut c = Config::from_json(CONFIG).unwrap();
        c.sprint.min_age_slots = 130;
        assert!(c.validate().is_err());
        let mut c = Config::from_json(CONFIG).unwrap();
        c.learning.promotion_min_trades = 5;
        assert!(c.validate().is_err());
        let mut c = Config::from_json(CONFIG).unwrap();
        c.filters.graded.max_launch_group_supply_pct = 140.0;
        assert!(c.validate().is_err());
    }

    #[test]
    fn the_sprint_lane_config_swaps_percent_stops_for_reserve_stops_and_keeps_the_insider_exits() {
        let base = Config::from_json(CONFIG).unwrap();
        let l = base.sprint.lane_config(&base);
        assert!(l.exits.tranches.is_empty() && l.exits.reserve_stops == Some(ReserveStops { below_entry_sol: 20.0, below_peak_sol: 40.0 }));
        assert_eq!((l.exits.max_hold_seconds, l.exits.hard_stop_pct), (600, -100.0));
        assert!(l.exits.exit_on_dev_sell && l.exits.sell_on_migration);
        assert_eq!(base.exits.max_hold_seconds, 300, "the main lane keeps its 5 minutes");
        assert!(base.exits.reserve_stops.is_none());
    }

    #[test]
    fn roundtrip_is_stable() {
        let c = Config::from_json(CONFIG).unwrap();
        let s = serde_json::to_string(&c).unwrap();
        assert_eq!(Config::from_json(&s).unwrap(), c);
    }

    #[test]
    fn rejects_bad_values() {
        let bad = CONFIG.replace("\"hardStopPct\": -15", "\"hardStopPct\": 5");
        assert!(Config::from_json(&bad).is_err());
        let unknown = CONFIG.replace("\"mode\": \"paper\"", "\"mode\": \"paper\", \"oops\": 1");
        assert!(Config::from_json(&unknown).is_err());
    }

    #[test]
    fn the_shipped_config_holds_the_defaults_of_the_new_sections_and_bad_values_are_refused() {
        let c = Config::from_json(CONFIG).unwrap();
        let st = &c.strategies;
        assert_eq!(st.meta_beta, MetaBeta::default());
        assert_eq!(st.meta_runner_dip, MetaRunnerDip::default());
        assert_eq!((st.setuh_preset_momentum.clone(), st.tjr_preset_momentum.clone()), (PresetMomentum::setuh(), PresetMomentum::tjr()));
        assert_eq!((st.meta.clone(), st.presets.clone(), st.structure.clone(), st.recheck.clone()), (MetaCfg::default(), PresetsCfg::default(), StructureCfg::default(), RecheckCfg::default()));
        assert_eq!(c.strategies.allocator, AllocatorCfg::default());
        assert!(c.strategies.allocator.enabled && c.strategies.allocator.exploration_floor_pct == 5.0 && c.strategies.allocator.min_trades == 30);
        for (from, to) in [("\"explorationFloorPct\": 5", "\"explorationFloorPct\": 80"), ("\"explorationFloorPct\": 5", "\"explorationFloorPct\": 0"), ("\"minTrades\": 30, \"halfLifeTrades\": 0", "\"minTrades\": 3, \"halfLifeTrades\": 0"), ("\"halfLifeTrades\": 0", "\"halfLifeTrades\": 5")] {
            assert!(Config::from_json(&CONFIG.replace(from, to)).is_err(), "{to}");
        }
        assert_eq!(c.market_mode, MarketModeCfg::default());
        assert_eq!(c.slicing, SliceCfg::default());
        // the preset numbers are the ones the traders stated
        assert_eq!((st.presets.setuh.new_pairs_min_mcap_usd, st.presets.setuh.final_stretch_max_age_mins, st.presets.setuh.final_stretch_max_dev_pct, st.presets.setuh.final_stretch_max_insiders_pct, st.presets.setuh.final_stretch_min_pro_traders, st.presets.setuh.final_stretch_min_mcap_usd), (7000.0, 40.0, 5.0, 20.0, 10, 8000.0));
        assert_eq!((st.presets.tjr.new_pairs_min_volume_usd, st.presets.tjr.final_stretch_min_mcap_usd, st.presets.tjr.migrated_min_liquidity_usd, st.presets.tjr.migrated_min_mcap_usd, st.presets.tjr.min_global_fees_sol), (50.0, 15000.0, 1000.0, 35000.0, 1.5));
        // the momentum thresholds the preset lanes use are the main lane's own
        assert_eq!(st.momentum_ref.observation, c.observation);
        assert_eq!(st.momentum_ref.entry, c.entry);
        // the dial can only lower risk, the pieces must be smaller than the trigger
        for (from, to) in [("\"coldSizeMult\": 0.5", "\"coldSizeMult\": 1.5"), ("\"coldOpenMult\": 0.5", "\"coldOpenMult\": 0"), ("\"chunkImpactPct\": 1", "\"chunkImpactPct\": 5"), ("\"maxChunks\": 12", "\"maxChunks\": 1"), ("\"preset\": \"setuh\"", "\"preset\": \"yolo\""), ("\"laneOptions\": {}", "\"laneOptions\": { \"quick-scalp\": { \"preset\": \"nope\" } }")] {
            assert!(Config::from_json(&CONFIG.replace(from, to)).is_err(), "{to}");
        }
        assert!(Config::from_json(&CONFIG.replace("\"laneOptions\": {}", "\"laneOptions\": { \"quick-scalp\": { \"requireStructure\": true, \"recheck\": true, \"preset\": \"tjr\" } }")).is_ok());
    }
}


// ---------------------------------------------------------------- launch metadata boost, deployer reputation, block 0, post-grad-boost (SPEC 6g)

/// A bounded score boost from launch metadata (arXiv 2607.02823: a Telegram link, the number of social links, an initial market cap
/// above 30 SOL). It is a boost on top of a score, never a lane, and never carries a coin over the bar alone. The learning loop may move
/// `maxPoints` by up to 20% but never above the hard cap of 8 points.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct LaunchBoostCfg {
    pub enabled: bool,
    /// Points a coin with a Telegram link, all three social links and an initial market cap over the line gets. Hard cap 8.
    pub max_points: f64,
    /// How the points split: Telegram, the number of links (0 to 3, a third each), the initial market cap. Only the shares matter.
    pub telegram_share: f64,
    pub socials_share: f64,
    pub mcap_share: f64,
    pub min_initial_mcap_sol: f64,
}

/// The most the launch metadata boost can ever add (a hard limit, not a setting).
pub const LAUNCH_BOOST_HARD_MAX: f64 = 8.0;
/// The most the proven deployer boost can ever add (a hard limit, not a setting).
pub const DEPLOYER_BOOST_HARD_MAX: f64 = 6.0;

impl Default for LaunchBoostCfg {
    fn default() -> Self {
        LaunchBoostCfg { enabled: true, max_points: 8.0, telegram_share: 3.0, socials_share: 3.0, mcap_share: 2.0, min_initial_mcap_sol: 30.0 }
    }
}

/// The deployer reputation table (madeonsol cutoffs: a vendor claim without published method) and the serial-launch screen
/// (arXiv 2610.41597: most collapses are one creator wallet; the one-hour and two-coin numbers are ours).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct DeployerCfg {
    pub enabled: bool,
    /// The table says "building" until our own create events cover this many days.
    pub history_days_needed: u32,
    pub recent_days: u32,
    pub proven_min_launches: u32,
    pub proven_min_bonds: u32,
    pub proven_lifetime_rate_pct: f64,
    pub proven_recent_rate_pct: f64,
    pub good_min_launches: u32,
    pub good_min_bonds: u32,
    pub good_lifetime_rate_pct: f64,
    pub good_recent_rate_pct: f64,
    /// Score points for a proven creator (hard cap 6).
    pub proven_boost_points: f64,
    /// A creator with at least this many launches and no bond at all is blocked.
    pub block_min_launches: u32,
    /// Serial-launch screen: skip a coin whose creator launched at least `serialMaxOther` other coins in the last `serialWindowMins`.
    pub serial_enabled: bool,
    pub serial_window_mins: u32,
    pub serial_max_other: u32,
}

impl Default for DeployerCfg {
    fn default() -> Self {
        DeployerCfg {
            enabled: true,
            history_days_needed: 3,
            recent_days: 30,
            proven_min_launches: 5,
            proven_min_bonds: 5,
            proven_lifetime_rate_pct: 40.0,
            proven_recent_rate_pct: 50.0,
            good_min_launches: 3,
            good_min_bonds: 3,
            good_lifetime_rate_pct: 25.0,
            good_recent_rate_pct: 30.0,
            proven_boost_points: 4.0,
            block_min_launches: 5,
            serial_enabled: true,
            serial_window_mins: 60,
            serial_max_other: 2,
        }
    }
}

/// The block-0 fee on non-dev buys in the creation block starts on this day (announced, rate unpublished). We only measure before and after.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct Block0Cfg {
    pub enabled: bool,
    /// UTC date (YYYY-MM-DD) the fee starts.
    pub fee_start_date: String,
    /// A coin counts as "bundled" when at least this many other wallets bought in the creation block.
    pub bundle_min_wallets: u32,
}

impl Default for Block0Cfg {
    fn default() -> Self {
        Block0Cfg { enabled: true, fee_start_date: "2026-12-04".into(), bundle_min_wallets: 3 }
    }
}

/// Paper lane `post-grad-boost`: after a coin graduates to PumpSwap, if the BOOST auto-buy (buy and burn) has been observed, buy within
/// `entryWithinSecs` of the migration and sell at `exitAfterSecs` or at the stop. Off by default; it also stays out of every coin until
/// the detector has seen `minObservations` boosts on coins we watched.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct PostGradBoost {
    pub enabled: bool,
    /// Watch migrated coins for the BOOST buy-and-burn even while the lane itself is off (a few node calls per migrated coin).
    pub detect: bool,
    pub style: String,
    pub size_sol: f64,
    pub entry_within_secs: u32,
    pub exit_after_secs: u32,
    pub stop_pct: f64,
    pub max_open: u32,
    /// Detector: how many migrated coins must show a buy-and-burn in their first minutes before the lane may trade.
    pub min_observations: u32,
    /// Seconds between price reads of a held coin.
    pub poll_secs: u32,
    /// How long after a migration a coin is watched for the boost.
    pub detect_secs: u32,
    /// A floor under the PumpSwap fee per side (percent) in the paper fill. 0 = the official market cap table alone
    /// (`pumpswap_fee_pct`); a larger number is used when it is above the table's.
    pub pool_fee_pct_per_side: f64,
}

/// Total fee per side (creator + protocol + LP, percent) on a canonical PumpSwap pool by market cap in SOL, from the official
/// table (pump-public-docs `docs/fees.png`, read 2026-12-23). Each row is (market cap from, percent).
const PUMPSWAP_FEE_TIERS: [(f64, f64); 25] = [
    (0.0, 1.25), (420.0, 1.20), (1470.0, 1.15), (2460.0, 1.10), (3440.0, 1.05), (4420.0, 1.00), (9820.0, 0.95), (14740.0, 0.90),
    (19650.0, 0.85), (24560.0, 0.80), (29470.0, 0.75), (34380.0, 0.70), (39300.0, 0.65), (44210.0, 0.60), (49120.0, 0.55),
    (54030.0, 0.53), (58940.0, 0.50), (63860.0, 0.48), (68770.0, 0.45), (73681.0, 0.43), (78590.0, 0.40), (83500.0, 0.38),
    (88400.0, 0.35), (93330.0, 0.33), (98240.0, 0.30),
];

pub fn pumpswap_fee_pct(mcap_sol: f64) -> f64 {
    PUMPSWAP_FEE_TIERS.iter().rev().find(|(from, _)| mcap_sol >= *from).map(|(_, pct)| *pct).unwrap_or(PUMPSWAP_FEE_TIERS[0].1)
}

impl PostGradBoost {
    /// The pool fee per side for a coin priced at `spot` SOL per token (pump.fun supply is 1 billion). An unknown price pays
    /// the dearest tier.
    pub fn pool_fee_pct(&self, spot: f64) -> f64 {
        pumpswap_fee_pct(spot * 1e9).max(self.pool_fee_pct_per_side)
    }
}

impl Default for PostGradBoost {
    fn default() -> Self {
        PostGradBoost { enabled: false, detect: true, style: "post-grad-boost".into(), size_sol: 0.1, entry_within_secs: 30, exit_after_secs: 300, stop_pct: 15.0, max_open: 2, min_observations: 3, poll_secs: 2, detect_secs: 300, pool_fee_pct_per_side: 0.0 }
    }
}

impl Config {
    /// Checks for the SPEC 6g settings.
    pub fn validate_6g(&self) -> Result<(), String> {
        let b = &self.launch_boost;
        if !(0.0..=LAUNCH_BOOST_HARD_MAX).contains(&b.max_points) || b.telegram_share < 0.0 || b.socials_share < 0.0 || b.mcap_share < 0.0 || b.telegram_share + b.socials_share + b.mcap_share <= 0.0 {
            return Err(format!("launchBoost: maxPoints must be between 0 and {LAUNCH_BOOST_HARD_MAX} (a hard cap) and the shares must not all be 0"));
        }
        let d = &self.deployers;
        if !(0.0..=DEPLOYER_BOOST_HARD_MAX).contains(&d.proven_boost_points) || d.recent_days == 0 || d.serial_window_mins == 0 || d.serial_max_other == 0 || d.block_min_launches == 0 {
            return Err(format!("deployers: provenBoostPoints must be between 0 and {DEPLOYER_BOOST_HARD_MAX} (a hard cap), the windows and counts above 0"));
        }
        let p = &self.post_grad_boost;
        if p.size_sol <= 0.0 || p.exit_after_secs == 0 || p.stop_pct <= 0.0 || p.stop_pct >= 100.0 || p.poll_secs == 0 || p.max_open == 0 {
            return Err("postGradBoost: the size, the exit time, the poll time and the open limit must be above 0 and the stop between 0 and 100".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests_6g {
    use super::*;
    const CONFIG: &str = include_str!("../../config.json");

    #[test]
    fn the_6g_settings_have_hard_caps_and_the_lane_ships_off() {
        let c = Config::from_json(CONFIG).unwrap();
        assert!(!c.post_grad_boost.enabled && c.post_grad_boost.detect);
        assert_eq!((c.launch_boost.max_points, c.launch_boost.min_initial_mcap_sol, c.deployers.proven_boost_points), (8.0, 30.0, 4.0));
        assert_eq!((c.deployers.proven_min_launches, c.deployers.proven_min_bonds, c.deployers.proven_lifetime_rate_pct, c.deployers.proven_recent_rate_pct, c.deployers.block_min_launches), (5, 5, 40.0, 50.0, 5));
        assert_eq!((c.post_grad_boost.entry_within_secs, c.post_grad_boost.exit_after_secs, c.post_grad_boost.stop_pct), (30, 300, 15.0));
        assert_eq!(c.block0.fee_start_date, "2026-12-04");
        let mut bad = c.clone();
        bad.launch_boost.max_points = 9.0;
        assert!(bad.validate().is_err(), "above the 8 point hard cap");
        let mut bad = c.clone();
        bad.deployers.proven_boost_points = 7.0;
        assert!(bad.validate().is_err(), "above the 6 point hard cap");
        let mut bad = c.clone();
        bad.post_grad_boost.stop_pct = 0.0;
        assert!(bad.validate().is_err());
    }

    #[test]
    fn the_followed_accounts_numbers_cannot_be_set_past_their_hard_limits() {
        let ok = Config::from_json(include_str!("../../config.json")).unwrap();
        assert_eq!((ok.x_monitor.follow.share_pct, ok.x_monitor.follow.min_poll_mins, ok.x_monitor.follow.boost_max, ok.x_monitor.follow.mute_min_signals, ok.x_monitor.follow.mute_below_hit_pct), (40, 10, 6.0, 15, 30.0));
        assert_eq!(ok.x_monitor.follow, XFollow::default());
        assert_eq!(ok.strategies.x_thesis, XThesis::default());
        assert_eq!((ok.learning.explore.idle_hours, ok.learning.explore.target_trades_per_day, ok.learning.explore.step_pct), (6, 30, 5.0));
        for (name, edit) in [
            ("share above 60", Box::new(|c: &mut Config| c.x_monitor.follow.share_pct = 61) as Box<dyn Fn(&mut Config)>),
            ("polling faster than every 10 minutes", Box::new(|c: &mut Config| c.x_monitor.follow.min_poll_mins = 9)),
            ("boost above 6", Box::new(|c: &mut Config| c.x_monitor.follow.boost_max = 6.5)),
            ("base above max", Box::new(|c: &mut Config| c.x_monitor.follow.boost_base = 7.0)),
            ("muting after fewer than 5 signals", Box::new(|c: &mut Config| c.x_monitor.follow.mute_min_signals = 4)),
            ("more than 50 accounts", Box::new(|c: &mut Config| c.x_monitor.follow.max_accounts = 51)),
            ("a lane without a stop", Box::new(|c: &mut Config| c.strategies.x_thesis.stop_pct = 5.0)),
        ] {
            let mut c = ok.clone();
            edit(&mut c);
            assert!(c.validate().is_err(), "{name} must be refused");
        }
    }
}


// ---------------------------------------------------------------- learning mode (paper curriculum)

/// The explorer lane: buys almost every coin that passes only the hard safety checks, at a random time 1 to 10 minutes into the coin's
/// life, with one fixed simple exit set and the smallest viable size. It exists to collect many labelled trades fast. Paper only.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct ExplorerCfg {
    pub style: String,
    /// Most entries in any rolling hour. The explorer never goes above it.
    pub cap_per_hour: u32,
    /// Trade size. The engine raises it if the fee gate (priority fee plus tip under 1% of the size) needs more.
    pub size_sol: f64,
    /// The entry moment is drawn once per coin, uniformly between these ages.
    pub min_entry_secs: u32,
    pub max_entry_secs: u32,
    /// The coin must have averaged at least this many trades a minute by then.
    pub min_trades_per_min: f64,
    pub tp_pct: f64,
    pub tp_sell_pct: f64,
    pub trail_pct: f64,
    pub stop_pct: f64,
    pub max_hold_seconds: u32,
    pub max_open: u32,
    /// Share of entries (percent) that also get the heavy holder reads (wallet balances, funding times). The rest use cheap signals only.
    pub holder_sample_pct: f64,
}

impl Default for ExplorerCfg {
    fn default() -> Self {
        ExplorerCfg { style: "explorer".into(), cap_per_hour: 12, size_sol: 0.1, min_entry_secs: 60, max_entry_secs: 600, min_trades_per_min: 1.0, tp_pct: 50.0, tp_sell_pct: 50.0, trail_pct: 20.0, stop_pct: -25.0, max_hold_seconds: 600, max_open: 10, holder_sample_pct: 10.0 }
    }
}

impl ExplorerCfg {
    /// The config the explorer runs on: everything off except one take-half step, a trail, a stop and a time stop. Only exits change here.
    pub fn lane_config(&self, base: &Config) -> Config {
        let mut c = base.clone();
        let e = &mut c.exits;
        e.tranches = vec![];
        e.trailing_stop_pct = 100.0;
        e.soft_stop_pct = -100.0;
        e.hard_stop_pct = -100.0;
        e.sell_below_average_entry = false;
        e.stall_exit.from_seconds = 1_000_000;
        e.stall_exit.to_seconds = 1_000_001;
        e.bleeder_exit.after_seconds = 1_000_000;
        e.volume_taper.last_below_baseline_pct = 0.0;
        e.momentum_death.min_buys_per_minute = 0.0;
        e.reserve_stops = None;
        e.ladder_trails = vec![];
        percent_exits(e, self.max_hold_seconds, self.stop_pct, self.tp_pct, self.tp_sell_pct, self.trail_pct, 1_000_000, 0.0);
        c
    }
}

/// Learning mode settings. `looseBounds` gives, per entry gate key, the value the gate has at strictness 0; a gate without one starts
/// `looseFactor` of its shipped value looser. Hard safety checks (Scam Shield), size, fees and loss limits are not gates and never relax.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct LearningModeCfg {
    pub enabled: bool,
    pub start_strictness: f64,
    pub min_strictness: f64,
    /// Largest move of the dial in one refit.
    pub step: f64,
    /// A refit and validation on the stored features after this many closed trades.
    pub refit_every: u32,
    /// No refit below this many closed trades.
    pub min_samples: u32,
    /// Share of the newest samples (percent) held out of training and used to judge the model.
    pub holdout_pct: f64,
    pub bootstrap_resamples: u32,
    pub loose_factor: f64,
    pub loose_bounds: std::collections::BTreeMap<String, f64>,
    /// Stored feature rows and old decision rows are dropped after this many days.
    pub retention_days: u32,
    /// Hard cap on stored feature rows (oldest go first).
    pub max_sample_rows: u32,
    pub explorer: ExplorerCfg,
}

impl Default for LearningModeCfg {
    fn default() -> Self {
        LearningModeCfg { enabled: true, start_strictness: 0.3, min_strictness: 0.0, step: 0.05, refit_every: 100, min_samples: 150, holdout_pct: 25.0, bootstrap_resamples: 1000, loose_factor: 0.6, loose_bounds: Default::default(), retention_days: 14, max_sample_rows: 60_000, explorer: ExplorerCfg::default() }
    }
}

impl LearningModeCfg {
    pub fn check(&self) -> Result<(), String> {
        let e = &self.explorer;
        if !(0.0..=1.0).contains(&self.start_strictness) || !(0.0..=1.0).contains(&self.min_strictness) || self.min_strictness > self.start_strictness || !(0.01..=0.5).contains(&self.step) {
            return Err("learningMode: strictness values are between 0 and 1 and the step between 0.01 and 0.5".into());
        }
        if self.refit_every < 10 || self.min_samples < 30 || !(10.0..=50.0).contains(&self.holdout_pct) || self.bootstrap_resamples < 200 || !(0.0..=0.95).contains(&self.loose_factor) || self.retention_days == 0 || self.max_sample_rows < 1000 {
            return Err("learningMode: refitEvery at least 10, minSamples at least 30, holdoutPct 10 to 50, resamples at least 200, looseFactor 0 to 0.95, retention above 0".into());
        }
        if e.style.is_empty() || e.cap_per_hour == 0 || e.cap_per_hour > 120 || e.size_sol <= 0.0 || e.min_entry_secs < 10 || e.max_entry_secs < e.min_entry_secs || e.max_entry_secs > 1800 || e.min_trades_per_min < 0.0 || e.stop_pct >= 0.0 || e.trail_pct <= 0.0 || e.trail_pct >= 100.0 || !(0.0..=100.0).contains(&e.tp_sell_pct) || e.tp_pct <= 0.0 || e.max_hold_seconds == 0 || e.max_open == 0 || !(0.0..=100.0).contains(&e.holder_sample_pct) {
            return Err("learningMode.explorer: a cap between 1 and 120 an hour, a positive size, an entry window of 10 to 1800 seconds, a negative stop, a trail between 0 and 100".into());
        }
        if self.loose_bounds.values().any(|v| !v.is_finite() || *v < 0.0) {
            return Err("learningMode.looseBounds: values must be numbers at or above 0".into());
        }
        Ok(())
    }
}
