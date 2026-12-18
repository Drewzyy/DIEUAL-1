//! Stock settings, saved in the database (kv) as one JSON value. Missing fields fall back to the defaults, so an older save still loads.

use super::extended::ExtendedHours;
use super::ledger::{AccountKind, FeeModel, SlipModel};
use super::lanes::{Params, LANES};
use super::scanner::Rules;
use crate::config::StockFocus;
use crate::db::Db;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const KEY: &str = "stocks.settings";
pub const CRYPTO_KEY: &str = "market.cryptoEnabled";
pub const REVIEWED_KEY: &str = "stocks.reviewedTrades";
/// Real money for stocks stays locked until this many paper trades were reviewed. In this stage it stays locked after that too.
pub const REVIEW_TARGET: u32 = 100;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    /// The Stocks market switch.
    pub enabled: bool,
    pub start_cash: f64,
    pub account: AccountKind,
    /// Each position is this many percent of the account, and risks at most `risk_pct` percent of it.
    pub size_pct: f64,
    pub risk_pct: f64,
    /// Paper only: take every trade, with no daily loss stop. Off applies `daily_loss_pct`.
    pub paper_unlimited: bool,
    pub daily_loss_pct: f64,
    pub max_open_per_lane: usize,
    pub max_open_total: usize,
    /// All lanes together may hold at most this percent of the account in one symbol (several lanes can trade the same symbol).
    pub max_symbol_pct: f64,
    /// Which symbols are traded. Starts as the two index ETFs, SPY and QQQ.
    pub focus: StockFocus,
    pub flatten_minutes_before_close: i64,
    pub fees: FeeModel,
    pub slip: SlipModel,
    pub rules: Rules,
    pub params: Params,
    /// Lane switches by id. A lane that is not listed is on.
    pub lanes: BTreeMap<String, bool>,
    pub news_enabled: bool,
    pub edgar_enabled: bool,
    pub finnhub_enabled: bool,
    /// Also listen to the news stream. The free plan may allow only one stream connection, so this is off and the app polls the news every minute.
    pub news_stream: bool,
    /// Run the exit comparison (the same entry with several exit rules).
    pub twins: bool,
    /// Pattern memory: stored history and the pattern vote.
    pub memory: PatternSettings,
    /// Time Travel: replay past days after hours.
    pub time_travel: TimeTravelSettings,
    /// Extended hours paper trading (pre-market and after hours) for the focus symbols.
    pub extended_hours: ExtendedHours,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct PatternSettings {
    /// Load history and keep the scenario store up to date (runs in the background when the market is closed).
    pub enabled: bool,
    /// How many years of one minute history to keep (older days are deleted).
    pub retention_years: u32,
    /// How many similar past days the matcher averages.
    pub k: usize,
    /// Let each stock lane consult the vote. It still changes nothing until the walk forward check passes.
    pub vote: bool,
}

impl Default for PatternSettings {
    fn default() -> Self {
        PatternSettings { enabled: true, retention_years: 10, k: 50, vote: true }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct TimeTravelSettings {
    pub enabled: bool,
    /// Replay speed as a multiple of real time (the cap).
    pub speed: f64,
    /// Pause while the laptop runs on battery.
    pub pause_on_battery: bool,
}

impl Default for TimeTravelSettings {
    fn default() -> Self {
        TimeTravelSettings { enabled: true, speed: 60.0, pause_on_battery: true }
    }
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            enabled: false,
            start_cash: 10_000.0,
            account: AccountKind::Margin,
            size_pct: 10.0,
            risk_pct: 0.5,
            paper_unlimited: true,
            daily_loss_pct: 3.0,
            max_open_per_lane: 5,
            max_open_total: 25,
            max_symbol_pct: 50.0,
            focus: StockFocus::default(),
            flatten_minutes_before_close: 5,
            fees: FeeModel::default(),
            slip: SlipModel::default(),
            rules: Rules::default(),
            params: Params::default(),
            lanes: BTreeMap::new(),
            news_enabled: true,
            edgar_enabled: true,
            finnhub_enabled: true,
            news_stream: false,
            twins: true,
            memory: PatternSettings::default(),
            time_travel: TimeTravelSettings::default(),
            extended_hours: ExtendedHours::default(),
        }
    }
}

impl Settings {
    pub fn load(db: &Db) -> Settings {
        db.kv_get(KEY).and_then(|j| serde_json::from_str(&j).ok()).unwrap_or_default()
    }

    pub fn save(&self, db: &Db) {
        if let Ok(j) = serde_json::to_string(self) {
            db.kv_set(KEY, &j);
        }
    }

    /// Seed the focus from config.json, only when the user has never saved stock settings.
    pub fn seed_focus(db: &Db, focus: &StockFocus) {
        if db.kv_get(KEY).is_none() {
            let mut s = Settings::default();
            s.focus = focus.clone();
            s.save(db);
        }
    }

    pub fn lane_on(&self, id: &str) -> bool {
        self.lanes.get(id).copied().unwrap_or(true)
    }

    pub fn set_lane(&mut self, id: &str, on: bool) -> Result<(), String> {
        if !LANES.iter().any(|l| l.id == id) {
            return Err(format!("unknown stock lane {id}"));
        }
        self.lanes.insert(id.to_string(), on);
        Ok(())
    }
}

pub fn crypto_enabled(db: &Db) -> bool {
    db.kv_get(CRYPTO_KEY).map(|v| v != "off").unwrap_or(true)
}

pub fn reviewed(db: &Db) -> u32 {
    db.kv_get(REVIEWED_KEY).and_then(|v| v.parse().ok()).unwrap_or(0)
}

/// What the Real money choice for stocks says. It never unlocks in this stage.
pub fn real_locked_text(reviewed: u32) -> String {
    if reviewed >= REVIEW_TARGET {
        "Locked. Real money for stocks is not built yet, so it stays off in this version.".to_string()
    } else {
        format!("Locked until {REVIEW_TARGET} stock paper trades are reviewed ({reviewed} so far).")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_safe_and_round_trip() {
        let s = Settings::default();
        assert!(!s.enabled, "stocks start off");
        assert!(s.paper_unlimited);
        assert!(s.lane_on("orb5"));
        let db = Db::open(":memory:").unwrap();
        assert_eq!(Settings::load(&db), s);
        let mut t = s.clone();
        t.enabled = true;
        t.set_lane("orb5", false).unwrap();
        t.fees.sec_per_million = 0.0;
        t.save(&db);
        let l = Settings::load(&db);
        assert!(l.enabled && !l.lane_on("orb5") && l.lane_on("orb15") && l.fees.sec_per_million == 0.0);
        assert!(t.set_lane("nope", true).is_err());
    }

    #[test]
    fn an_older_save_with_fewer_fields_still_loads() {
        let db = Db::open(":memory:").unwrap();
        db.kv_set(KEY, r#"{"enabled":true,"startCash":2500}"#);
        let s = Settings::load(&db);
        assert!(s.enabled && s.start_cash == 2500.0 && s.size_pct == 10.0);
        db.kv_set(KEY, "garbage");
        assert!(!Settings::load(&db).enabled);
    }

    #[test]
    fn focus_defaults_to_spy_and_qqq_and_is_seeded_from_config_once() {
        use crate::config::{Config, FocusMode};
        let s = Settings::default();
        assert_eq!(s.focus.symbols, vec!["SPY", "QQQ"]);
        assert_eq!(s.focus.mode, FocusMode::Focus);
        let cfg = Config::from_json(include_str!("../../../config.json")).unwrap();
        assert_eq!(cfg.stocks.focus, s.focus, "the shipped config and the built in default agree");
        let db = Db::open(":memory:").unwrap();
        let mut f = cfg.stocks.focus.clone();
        f.mode = FocusMode::Wide;
        Settings::seed_focus(&db, &f);
        assert_eq!(Settings::load(&db).focus.mode, FocusMode::Wide);
        f.mode = FocusMode::FocusPlus;
        Settings::seed_focus(&db, &f);
        assert_eq!(Settings::load(&db).focus.mode, FocusMode::Wide, "a saved choice is never overwritten");
        db.kv_set(KEY, r#"{"enabled":true,"focus":{"mode":"focusPlus"}}"#);
        let l = Settings::load(&db);
        assert!(l.focus.mode == FocusMode::FocusPlus && l.focus.symbols.len() == 2 && l.max_symbol_pct == 50.0);
        assert!(super::super::runtime::validate(&l).is_ok());
        let mut bad = l.clone();
        bad.focus.symbols = vec![];
        assert!(super::super::runtime::validate(&bad).is_err());
    }

    #[test]
    fn crypto_switch_defaults_on_and_real_money_text() {
        let db = Db::open(":memory:").unwrap();
        assert!(crypto_enabled(&db));
        db.kv_set(CRYPTO_KEY, "off");
        assert!(!crypto_enabled(&db));
        assert_eq!(real_locked_text(12), "Locked until 100 stock paper trades are reviewed (12 so far).");
        assert!(real_locked_text(100).contains("not built"));
        assert!(!real_locked_text(5).contains('\u{2014}'));
    }
}
