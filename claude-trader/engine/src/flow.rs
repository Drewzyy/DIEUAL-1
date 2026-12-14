//! Trades per day and "Why no trade" per lane (SPEC 6h). Read only: counts of real rows (positions and decisions) of the last 24 hours.
//!
//! Paper trading needs volume to learn from. This shows, for every lane, how many paper trades it made, how many coins it turned down,
//! and which gate turned down the most. It changes nothing by itself; the paper exploration budget (learning.rs) reads the same facts.

use crate::learning::ExploreChange;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const DAY_MS: i64 = 86_400_000;
const SIX_H_MS: i64 = 6 * 3_600_000;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Blocker {
    pub gate: String,
    pub count: u32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct LaneFlow {
    pub lane: String,
    pub name: String,
    pub on: bool,
    /// Why the lane may not trade right now (switched off, paused), else empty.
    pub off_reason: String,
    pub trades_24h: u32,
    pub trades_6h: u32,
    pub last_trade_ms: i64,
    /// Coins the lane turned down in the last 24 hours, and the gates that did it, most first (at most 4).
    pub turned_down: u32,
    pub blockers: Vec<Blocker>,
    /// Exploration steps in force for this lane (revert them in Settings, Learning).
    pub explore: Vec<ExploreChange>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct FlowView {
    pub ts: i64,
    pub total_24h: u32,
    /// The soft daily goal (all lanes together). The live gate and every limit ignore it.
    pub target: u32,
    pub explore_enabled: bool,
    pub explore_idle_hours: u32,
    pub explore_step_pct: f64,
    /// The smallest paper size that passes the fee gate (what an exploring lane trades at its floor).
    pub min_viable_sol: f64,
    pub lanes: Vec<LaneFlow>,
    pub demo: bool,
}

/// Digits and decimals become `#`, spaces collapse, and the text is cut: "buyers 12 (needs 25)" and "buyers 9 (needs 25)" are one gate.
pub fn normalize(s: &str) -> String {
    let mut out = String::new();
    let mut in_num = false;
    for ch in s.chars() {
        if ch.is_ascii_digit() || (in_num && (ch == '.' || ch == ',')) {
            if !in_num {
                out.push('#');
                in_num = true;
            }
        } else {
            in_num = false;
            out.push(ch);
        }
    }
    let t = out.split_whitespace().collect::<Vec<_>>().join(" ");
    let t = t.trim_end_matches(['.', ';', ',', ' ']);
    let mut r: String = t.chars().take(90).collect();
    if let Some(c) = r.chars().next() {
        if c.is_lowercase() {
            r = c.to_uppercase().collect::<String>() + &r[c.len_utf8()..];
        }
    }
    r
}

/// The words for a risk-gate code.
pub fn risk_gate_text(code: &str) -> String {
    match code {
        "FEE_GATE" => "Fee gate: the fee is over 1% of the trade size".into(),
        "BREAK_EVEN" => "Break-even is too close to the first take-profit".into(),
        "MAX_OPEN" | "ALLOC_MAX_OPEN" | "MARKET_COLD_MAX_OPEN" => "Open position limit".into(),
        "TRADES_PER_DAY" => "Daily trade limit of the lane".into(),
        "EXPOSURE" => "Total exposure limit".into(),
        "COOLDOWN" => "Cooldown on this coin".into(),
        "ALREADY_OPEN" => "A position in this coin is already open".into(),
        "REGIME_PAUSE" => "Paused: the last 20 trades were poor".into(),
        "SLIPPAGE_PAUSE" => "Paused: buy slippage too high".into(),
        "ALLOC_PAUSED" => "Strategy allocator paused the lane".into(),
        "ALLOC_COIN_FULL" => "Allocator: lanes already hold the most one coin may carry".into(),
        "MARKET_COLD_LANE" => "Market mode is Cold: lane paused".into(),
        "NO_CURVE_DATA" => "No curve data for the coin yet".into(),
        "CURVE_COMPLETE" => "The bonding curve is complete".into(),
        "COST_VS_R" => "Round-trip cost too high against the stop distance".into(),
        other => normalize(&other.replace('_', " ").to_lowercase()),
    }
}

/// The gate a blocked coin is counted under, from a lane decision row.
pub fn gate_of(code: &str, detail: &str) -> String {
    let d = detail.trim();
    match code {
        "LANE_WINDOW" => {
            // "Not entered: watch time is over. Closest: <the last thing it waited for>"
            match d.split_once("Closest: ") {
                Some((_, c)) if c.trim() != "nothing recorded" && !c.trim().is_empty() => normalize(c),
                _ => "Never came close to any rule".into(),
            }
        }
        "LANE_RULE" => normalize(d.strip_prefix("Not entered: ").unwrap_or(d)),
        "LANE_VETO" => match d.split_once(" but ") {
            Some((_, why)) => normalize(why),
            None => normalize(d),
        },
        c => risk_gate_text(c),
    }
}

/// The top gates of a lane from grouped rows (gate text, count), merged and sorted.
pub fn top(counts: BTreeMap<String, u32>, n: usize) -> Vec<Blocker> {
    let mut v: Vec<Blocker> = counts.into_iter().map(|(gate, count)| Blocker { gate, count }).collect();
    v.sort_by(|a, b| b.count.cmp(&a.count).then(a.gate.cmp(&b.gate)));
    v.truncate(n);
    v
}

/// The blockers of every lane from the database rows of the last 24 hours.
pub fn blockers_by_lane(lane_rows: &[(String, String, String, u32)], momentum_rows: &[(String, u32)]) -> BTreeMap<String, (u32, Vec<Blocker>)> {
    let mut by: BTreeMap<String, BTreeMap<String, u32>> = BTreeMap::new();
    for (lane, code, detail, n) in lane_rows {
        *by.entry(lane.clone()).or_default().entry(gate_of(code, detail)).or_default() += n;
    }
    // the main lane: the gate labels the picker wrote on every scored coin it did not pick
    let m = by.entry(crate::learning::MAIN_LANE.to_string()).or_default();
    for (gates, n) in momentum_rows {
        let labels: Vec<&str> = gates.split('|').filter(|g| !g.is_empty()).collect();
        if labels.is_empty() {
            *m.entry("Score under the bar".to_string()).or_default() += n;
        }
        for l in labels {
            *m.entry(normalize(l)).or_default() += n;
        }
    }
    by.into_iter()
        .map(|(lane, counts)| {
            let total: u32 = counts.values().sum();
            (lane, (total, top(counts, 4)))
        })
        .collect()
}

pub fn build(trader: &crate::trader::Trader, now: i64) -> FlowView {
    let counts = trader.db.trades_by_lane_since(now - DAY_MS);
    let recent = trader.db.trades_by_lane_since(now - SIX_H_MS);
    let blocks = blockers_by_lane(&trader.db.lane_block_rows(now - DAY_MS), &trader.db.momentum_gate_rows(now - DAY_MS));
    let mut lanes = vec![];
    for l in &trader.lanes {
        if crate::learning::is_shadow(&l.style) || l.style == crate::learning::SHADOW_LANE || trader.is_learning_lane(&l.style) {
            continue; // the learning lane is counted on its own card
        }
        let n24 = counts.iter().find(|c| c.0 == l.style).map(|c| c.1).unwrap_or(0);
        let n6 = recent.iter().find(|c| c.0 == l.style).map(|c| c.1).unwrap_or(0);
        let last = counts.iter().find(|c| c.0 == l.style).map(|c| c.2).unwrap_or_else(|| trader.db.last_trade_ms(&l.style));
        let (turned_down, blockers) = blocks.get(&l.style).cloned().unwrap_or_default();
        let off_reason = if !trader.lane_enabled(&l.style) {
            "Switched off".to_string()
        } else if let Some(n) = trader.lane_pause_note(&l.style) {
            format!("Paused: {}", n.split(':').next().unwrap_or("").trim())
        } else if trader.mode_pauses(&l.style) {
            "Paused by the market mode (Cold)".to_string()
        } else {
            String::new()
        };
        lanes.push(LaneFlow { lane: l.style.clone(), name: crate::lab::lane_label(&l.style), on: trader.lane_enabled(&l.style), off_reason, trades_24h: n24, trades_6h: n6, last_trade_ms: last, turned_down, blockers, explore: trader.learner.explore_changes(&l.style) });
    }
    let total = lanes.iter().map(|l| l.trades_24h).sum();
    let ex = &trader.cfg.learning.explore;
    FlowView { ts: now, total_24h: total, target: trader.target_trades_per_day(), explore_enabled: trader.volume_goal_on(), explore_idle_hours: ex.idle_hours, explore_step_pct: ex.step_pct, min_viable_sol: trader.alloc_min_viable(), lanes, demo: false }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_do_not_make_two_gates_out_of_one() {
        assert_eq!(normalize("buyers 12 (needs 25)"), "Buyers # (needs #)");
        assert_eq!(normalize("buyers 9 (needs 25)."), "Buyers # (needs #)");
        assert_eq!(normalize("progress 5.5% outside 8 to 30%"), "Progress #% outside # to #%");
        assert_eq!(normalize("market cap 1,250 SOL"), "Market cap # SOL");
        assert!(normalize(&"x".repeat(300)).chars().count() <= 90);
    }

    #[test]
    fn each_kind_of_decision_row_gives_its_gate() {
        assert_eq!(gate_of("LANE_WINDOW", "Not entered: watch time is over. Closest: waiting for a 10% pullback (now 3%, +5% since the post 90 s ago)"), "Waiting for a #% pullback (now #%, +#% since the post # s ago)");
        assert_eq!(gate_of("LANE_WINDOW", "Not entered: the coin went quiet. Closest: nothing recorded"), "Never came close to any rule");
        assert_eq!(gate_of("LANE_RULE", "Not entered: dipped 61% from its high (limit 50%)"), "Dipped #% from its high (limit #%)");
        assert_eq!(gate_of("LANE_VETO", "The rules said enter (named by @a) but Scam Shield: creator holds 12% of the supply"), "Scam Shield: creator holds #% of the supply");
        assert_eq!(gate_of("FEE_GATE", "[x] Priority fee"), "Fee gate: the fee is over 1% of the trade size");
        assert_eq!(gate_of("SOME_NEW_CODE", ""), "Some new code");
    }

    #[test]
    fn the_main_lane_reads_the_picker_gates_and_every_lane_gets_its_top_blockers() {
        let rows = vec![
            ("grad-confirm".to_string(), "LANE_RULE".to_string(), "Not entered: buyers 3 (needs 5)".to_string(), 40u32),
            ("grad-confirm".to_string(), "LANE_RULE".to_string(), "Not entered: buyers 4 (needs 5)".to_string(), 30),
            ("grad-confirm".to_string(), "LANE_VETO".to_string(), "The rules said enter (x) but Scam Shield: top holder 9%".to_string(), 5),
            ("grad-confirm".to_string(), "FEE_GATE".to_string(), "Priority fee".to_string(), 2),
            ("quick-scalp".to_string(), "LANE_WINDOW".to_string(), "Not entered: watch time is over. Closest: nothing recorded".to_string(), 9),
        ];
        let m = vec![("buyers 3 (needs 5)|ratio 1.2 (needs 2)".to_string(), 10u32), ("buyers 4 (needs 5)".to_string(), 6), (String::new(), 4)];
        let b = blockers_by_lane(&rows, &m);
        let gc = &b["grad-confirm"];
        assert_eq!(gc.0, 77);
        assert_eq!(gc.1[0], Blocker { gate: "Buyers # (needs #)".into(), count: 70 }, "the two buyer texts are one gate and the biggest");
        assert_eq!(gc.1.len(), 3);
        assert_eq!(b["quick-scalp"].1[0].gate, "Never came close to any rule");
        let mo = &b["momentum"];
        assert_eq!(mo.1[0], Blocker { gate: "Buyers # (needs #)".into(), count: 16 });
        assert!(mo.1.iter().any(|x| x.gate == "Score under the bar" && x.count == 4));
    }

    use crate::config::Config;
    use crate::db::{Db, DecisionRow};
    use crate::hub::Hub;
    use crate::rpc::now_ms;
    use crate::trader::Trader;
    use std::sync::Arc;

    fn trader() -> (Arc<Trader>, Arc<Db>) {
        let cfg = Config::from_json(include_str!("../../config.json")).unwrap();
        let db = Arc::new(Db::open(":memory:").unwrap());
        let dir = std::env::temp_dir().join(format!("ct-flow-{}", now_ms()));
        (Trader::new(cfg, db.clone(), Hub::new(), crate::rpc::TradeFeed::offline(), None, 150.0, dir, true), db)
    }

    fn dec(db: &Db, ts: i64, stage: &str, reason: &str, detail: &str) {
        db.insert_decision(&DecisionRow { ts, mint: "M".into(), symbol: "S".into(), stage: stage.into(), outcome: "block".into(), reason: reason.into(), detail: detail.into(), verdict: String::new() });
    }

    fn pos(db: &Db, lane: &str, ms: i64) {
        db.with_conn(|c| c.execute("INSERT INTO positions(lane,mint,symbol,state,kind,entry_ms,size_sol) VALUES(?,?,?,?,?,?,0.1)", rusqlite::params![lane, "m", "S", "closed", "trade", ms]).unwrap());
    }

    #[test]
    fn the_view_counts_paper_trades_per_lane_and_total_and_says_which_gate_blocked_the_most() {
        let (t, db) = trader();
        let now = now_ms();
        for i in 0..4 {
            pos(&db, "grad-confirm", now - i * 60_000);
        }
        pos(&db, "grad-confirm", now - 10 * 3_600_000); // inside 24 h, outside 6 h
        pos(&db, "quick-scalp", now - 3_600_000);
        pos(&db, "shadow-grad-confirm", now); // a test lane is not a lane
        pos(&db, "quick-scalp", now - 30 * 3_600_000); // older than a day
        for i in 0..12 {
            dec(&db, now - 1000 * i, "lane:grad-confirm", "LANE_RULE", &format!("Not entered: buyers {} (needs 5)", i % 4));
        }
        for _ in 0..3 {
            dec(&db, now - 5000, "lane:grad-confirm", "LANE_VETO", "The rules said enter (x) but Scam Shield: creator holds 12% of the supply");
        }
        dec(&db, now - 5000, "risk-gate", "FEE_GATE", "[grad-confirm] Priority fee + tip is 0.001 SOL");
        dec(&db, now - 5000, "lane:grad-confirm", "LANE_RULE", "Not entered: buyers 1 (needs 5)");
        dec(&db, now - 3 * 86_400_000, "lane:grad-confirm", "LANE_RULE", "Not entered: too old to count");
        let v = build(&t, now);
        let lane = |n: &str| v.lanes.iter().find(|l| l.lane == n).unwrap().clone();
        let g = lane("grad-confirm");
        assert_eq!((g.trades_24h, g.trades_6h), (5, 4));
        assert_eq!(lane("quick-scalp").trades_24h, 1);
        assert_eq!(v.total_24h, 6, "a test lane and trades older than a day are not counted");
        assert_eq!(v.target, 30);
        assert_eq!(g.turned_down, 12 + 3 + 1 + 1);
        assert_eq!(g.blockers[0], Blocker { gate: "Buyers # (needs #)".into(), count: 13 });
        assert!(g.blockers.iter().any(|b| b.gate == "Scam Shield: creator holds #% of the supply" && b.count == 3));
        assert!(g.blockers.iter().any(|b| b.gate.starts_with("Fee gate")));
        assert!(!g.blockers.iter().any(|b| b.gate.contains("too old")));
        assert!(v.lanes.iter().all(|l| !l.lane.starts_with("shadow")));
        assert!(v.lanes.iter().any(|l| l.lane == "x-thesis"), "the new lane is in the list");
        assert!(v.explore_enabled && (v.min_viable_sol - 0.053).abs() < 0.01);
        // the card shows what the exploration budget did and how to see it was reverted
        assert!(g.explore.is_empty());
        t.set_lane_enabled("grad-confirm", false).unwrap();
        assert_eq!(build(&t, now).lanes.iter().find(|l| l.lane == "grad-confirm").unwrap().off_reason, "Switched off");
        t.set_explore_enabled(false);
        assert!(!build(&t, now).explore_enabled);
    }
}
