//! "Why no trades?": what happened to the coins of the last hour, stage by stage, the five reasons that stopped the most of them in plain
//! words, and the switches and connections that can stop everything (Crypto market, paper mode, kill switch, feeds, the node). Read-only:
//! it counts rows the engine already wrote and never changes how the bot trades. The text report masks keys (it never holds one: the node
//! address goes through `net::mask`, and the whole report is masked again before it is shown).

use crate::db::Db;
use serde::Serialize;

/// The window of the report.
pub const WINDOW_MS: i64 = 3_600_000;

/// What the engine knows about its own state, filled in by the caller.
#[derive(Debug, Clone, Default)]
pub struct Inputs {
    pub version: String,
    pub crypto_on: bool,
    pub paper: bool,
    pub killed: bool,
    pub updating: bool,
    pub coins_feed: bool,
    pub trades_feed: bool,
    pub last_trade_ago_s: Option<i64>,
    pub trades_last_hour: u64,
    pub watched: u32,
    pub feed_warning: String,
    pub node: String,
    pub helius_key: bool,
    pub node_ok: u64,
    pub node_shed: u64,
    pub node_limited: u64,
    pub node_failed: u64,
    pub node_limited_ago_s: Option<i64>,
    pub node_shed_ago_s: Option<i64>,
    pub credits: f64,
    pub budget: f64,
    pub level: u8,
    pub open_positions: usize,
    pub learning_on: bool,
    pub paper_unlimited: bool,
}

#[derive(Debug, Clone, Serialize, Default, PartialEq)]
pub struct Item {
    pub name: String,
    pub ok: bool,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Default, PartialEq)]
pub struct Stage {
    pub label: String,
    pub count: i64,
}

#[derive(Debug, Clone, Serialize, Default, PartialEq)]
pub struct LaneRow {
    pub lane: String,
    /// Coins this lane's rules said "enter" on (or, for momentum, picked), and positions it opened.
    pub candidates: i64,
    pub fills: i64,
}

#[derive(Debug, Clone, Serialize, Default, PartialEq)]
pub struct Reason {
    pub code: String,
    pub count: i64,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Diag {
    pub ts: i64,
    pub headline: String,
    pub status: Vec<Item>,
    pub stages: Vec<Stage>,
    pub lanes: Vec<LaneRow>,
    pub top_reasons: Vec<Reason>,
    pub fills: i64,
}

/// The same reason in plain words. Unknown codes are shown as they are.
pub fn plain_reason(code: &str) -> String {
    let t = match code {
        "QUIET" => "The coin got almost no trades in its first minute, so the chain checks were not spent on it",
        "LOW_SCORE" => "The coin's score was under the bar (80) when its first minute ended",
        "GATE" => "The coin scored well but a rule stopped it (buying not speeding up, too few buyers, a one-sided market)",
        "LANE_WINDOW" => "A strategy lane watched the coin until its time ran out and the lane's setup never appeared",
        "LANE_RULE" => "A strategy lane looked at the coin and its rules said no",
        "LANE_VETO" => "A strategy lane wanted the coin but Scam Shield's shared checks said no",
        "COPYCAT" => "The name or symbol is almost the same as a coin that was trending in the last day",
        "NO_IMAGE" => "The coin has no image",
        "NO_SOCIALS" => "The coin links no website, X or Telegram page",
        "METADATA_UNRESOLVED" => "The coin's metadata link did not open within 2 seconds",
        "METADATA_MISSING" => "The coin has no metadata link",
        "UNDECIDED_MINT_ACCOUNT" => "The coin's mint could not be read from the chain (the node was busy or refusing calls)",
        "UNDECIDED_NODE" => "The node could not be asked about the coin after several tries",
        "UNDECIDED_DEV_SNIPE" | "UNDECIDED_BUNDLE" => "The launch transactions could not be read from the chain (the node was busy or refusing calls)",
        "MINT_AUTHORITY" => "The creator can still mint more of the coin (Scam Shield hard block)",
        "FREEZE_AUTHORITY" => "The creator can freeze holders (Scam Shield hard block)",
        "BUNDLE_BURST" | "BUNDLE_SUPPLY" | "BUNDLE" => "Many wallets bought in the same block as the launch (a bundle)",
        "DEV_SNIPE" => "The creator bought again in the very first block (dev snipe)",
        "LAUNCH_SLOT_PULL" | "LAUNCH_SLOT_SINGLE" | "LAUNCH_GROUP_SUPPLY" => "The wallets that bought at launch could take out too much SOL or hold too much supply",
        "CHASE_RISK" => "The price was already more than 3 times the launch price",
        "WASH_VOLUME" => "The trading looks like a few wallets trading with each other",
        "RUGCHECK_RUGGED" | "RUGCHECK_DANGER" => "RugCheck flagged the coin as dangerous",
        "CREATOR_BLACKLISTED" => "The creator rugged an earlier coin",
        "MAYHEM_MODE" => "The coin is a mayhem-mode coin (never traded)",
        "BACKLOG" => "Too many coins were being checked at once and this one was skipped",
        "CRYPTO_OFF" => "The Crypto market switch is off, so no new crypto positions are opened",
        "KILLED" => "The kill switch is on",
        "UPDATING" => "An update is being installed",
        "LANE_OFF" => "The lane is switched off",
        "LANE_PAUSED" => "The lane is paused",
        "PAPER_OPEN_CAP" => "The paper limit of open positions across all lanes is reached",
        "MARKET_COLD_LANE" | "MARKET_COLD_MAX_OPEN" => "The market mode is Cold, which pauses fresh-launch lanes or halves their open positions",
        "ALLOC_COIN_FULL" | "ALLOC_MAX_OPEN" | "ALLOC_PAUSED" => "The strategy allocator is holding this lane back",
        "COST_VS_R" => "The trading cost is too big compared with the lane's stop distance",
        "LEARNED_SCORE" => "The learned filter says this kind of coin has not paid",
        "EXPLORER_CAP" => "The learning lane reached its hourly cap",
        "EXPLORER_MAX_OPEN" => "The learning lane has all its open positions in use",
        "EXPLORER_HARD" => "The learning lane's hard safety checks said no",
        "EXPLORER_ENTRY" => "The learning lane could not open the position",
        "NO_CURVE_DATA" => "No price data for the coin yet",
        "CURVE_COMPLETE" | "NEAR_GRADUATION" => "The coin was about to leave the bonding curve",
        "NON_SOL_QUOTE" => "The coin is not paired with SOL",
        _ => "",
    };
    if t.is_empty() { code.to_string() } else { t.to_string() }
}

fn n(db: &Db, sql: &str, since: i64) -> i64 {
    db.with_conn(|c| c.query_row(sql, [since], |r| r.get::<_, i64>(0)).unwrap_or(0))
}

/// Count the last hour out of the database and combine it with the live state.
pub fn build(db: &Db, now: i64, i: &Inputs) -> Diag {
    let since = now - WINDOW_MS;
    let seen = n(db, "SELECT COUNT(*) FROM tokens_seen WHERE ts>=?", since);
    let checked = n(db, "SELECT COUNT(DISTINCT mint) FROM decisions WHERE ts>=? AND stage='chain'", since);
    let quiet = n(db, "SELECT COUNT(DISTINCT mint) FROM decisions WHERE ts>=? AND reason='QUIET'", since);
    let shield_blocked = n(db, "SELECT COUNT(DISTINCT mint) FROM decisions WHERE ts>=? AND outcome='block' AND stage IN ('cheap-prefilter','chain','rugcheck','rugcheck-fallback','launch-grade')", since);
    let scored = n(db, "SELECT COUNT(*) FROM scores WHERE ts>=? AND trades>0", since);
    let picked = n(db, "SELECT COUNT(*) FROM scores WHERE ts>=? AND picked=1", since);
    let lane_wanted = n(db, "SELECT COUNT(DISTINCT mint||stage) FROM decisions WHERE ts>=? AND stage LIKE 'lane:%' AND (outcome='pass' OR reason='LANE_VETO')", since);
    let fills = n(db, "SELECT COUNT(*) FROM positions WHERE entry_ms>=? AND kind='trade'", since);
    let stages = vec![
        Stage { label: "Coins seen".into(), count: seen },
        Stage { label: "Trades received on them".into(), count: i.trades_last_hour as i64 },
        Stage { label: "Coins whose chain checks ran".into(), count: checked },
        Stage { label: "Coins left unchecked because they never got going".into(), count: quiet },
        Stage { label: "Coins stopped by Scam Shield".into(), count: shield_blocked },
        Stage { label: "Coins scored with trades".into(), count: scored },
        Stage { label: "Coins the main lane picked".into(), count: picked },
        Stage { label: "Times a strategy lane wanted a coin".into(), count: lane_wanted },
        Stage { label: "Paper positions opened".into(), count: fills },
    ];
    // candidates and fills per lane
    let mut lanes: Vec<LaneRow> = vec![];
    db.with_conn(|c| {
        let mut cand: std::collections::BTreeMap<String, i64> = Default::default();
        if let Ok(mut st) = c.prepare("SELECT substr(stage,6), COUNT(DISTINCT mint) FROM decisions WHERE ts>=? AND stage LIKE 'lane:%' AND (outcome='pass' OR reason='LANE_VETO') GROUP BY stage") {
            if let Ok(rows) = st.query_map([since], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))) {
                for (l, k) in rows.flatten() {
                    cand.insert(l, k);
                }
            }
        }
        cand.insert("momentum".into(), picked);
        let mut fill: std::collections::BTreeMap<String, i64> = Default::default();
        if let Ok(mut st) = c.prepare("SELECT lane, COUNT(*) FROM positions WHERE entry_ms>=? AND kind='trade' GROUP BY lane") {
            if let Ok(rows) = st.query_map([since], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))) {
                for (l, k) in rows.flatten() {
                    fill.insert(l, k);
                }
            }
        }
        let names: std::collections::BTreeSet<String> = cand.keys().chain(fill.keys()).cloned().collect();
        for l in names {
            let row = LaneRow { candidates: cand.get(&l).copied().unwrap_or(0), fills: fill.get(&l).copied().unwrap_or(0), lane: l };
            if row.candidates > 0 || row.fills > 0 {
                lanes.push(row);
            }
        }
    });
    lanes.sort_by(|a, b| b.fills.cmp(&a.fills).then(b.candidates.cmp(&a.candidates)).then(a.lane.cmp(&b.lane)));
    // the five reasons that stopped the most coins
    let mut reasons: Vec<Reason> = vec![];
    db.with_conn(|c| {
        if let Ok(mut st) = c.prepare("SELECT reason, COUNT(DISTINCT mint||stage) FROM decisions WHERE ts>=? AND outcome='block' AND reason<>'' GROUP BY reason ORDER BY COUNT(DISTINCT mint||stage) DESC, reason LIMIT 5") {
            if let Ok(rows) = st.query_map([since], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))) {
                for (code, count) in rows.flatten() {
                    reasons.push(Reason { text: plain_reason(&code), code, count });
                }
            }
        }
    });
    let status = status_items(i);
    let headline = headline(i, fills, &reasons);
    Diag { ts: now, headline, status, stages, lanes, top_reasons: reasons, fills }
}

fn ago(s: Option<i64>) -> String {
    match s {
        None => "never since the app started".into(),
        Some(s) if s < 90 => format!("{s} s ago"),
        Some(s) if s < 5400 => format!("{} min ago", s / 60),
        Some(s) => format!("{} h ago", s / 3600),
    }
}

pub fn status_items(i: &Inputs) -> Vec<Item> {
    let mut v = vec![];
    v.push(Item { name: "Crypto market switch".into(), ok: i.crypto_on, text: if i.crypto_on { "On".into() } else { "OFF: no new crypto positions are opened (Stocks view > Markets)".into() } });
    v.push(Item { name: "Mode".into(), ok: true, text: if i.paper { if i.paper_unlimited { "Paper (takes every trade it can)".into() } else { "Paper".into() } } else { "Live".into() } });
    v.push(Item { name: "Kill switch".into(), ok: !i.killed && !i.updating, text: if i.killed { "ON: no new entries until you press Resume trading".into() } else if i.updating { "An update is being installed: no new entries".into() } else { "Off".into() } });
    let feed_ok = i.coins_feed && i.trades_feed && i.feed_warning.is_empty();
    let mut ft = format!("New-coin feed {}, trade feed {}, newest trade {}, {} coins watched", if i.coins_feed { "connected" } else { "DISCONNECTED" }, if i.trades_feed { "connected" } else { "DISCONNECTED" }, ago(i.last_trade_ago_s), i.watched);
    if !i.feed_warning.is_empty() {
        ft.push_str(&format!(". Warning: {}", i.feed_warning));
    }
    v.push(Item { name: "Feed health".into(), ok: feed_ok, text: ft });
    let node_bad = i.node_limited > 0 && i.node_limited_ago_s.is_some_and(|s| s < 900);
    let mut nt = format!("{} answered, {} refused by our own queue (busy), {} refused by the node (429), {} failed. {}", i.node_ok, i.node_shed, i.node_limited, i.node_failed, if i.helius_key { "A Helius key is saved." } else { "No Helius key (public node)." });
    if i.node_limited > 0 {
        nt.push_str(&format!(" Last 429: {}.", ago(i.node_limited_ago_s)));
    }
    if i.node_shed > 0 {
        nt.push_str(&format!(" Last busy refusal: {}.", ago(i.node_shed_ago_s)));
    }
    v.push(Item { name: "Node".into(), ok: !node_bad, text: nt });
    if i.budget > 0.0 {
        let lvl = match i.level { 0 => "normal", 1 => "saving", _ => "minimum" };
        v.push(Item { name: "Helius budget".into(), ok: i.level == 0, text: format!("{:.0} of {:.0} credits used today (estimate), throttle level: {lvl}", i.credits, i.budget) });
    }
    v.push(Item { name: "Learning lane".into(), ok: i.learning_on, text: if i.learning_on { "On".into() } else { "Off".into() } });
    v.push(Item { name: "Open positions".into(), ok: true, text: i.open_positions.to_string() });
    v
}

/// One sentence on what most likely explains the hour.
pub fn headline(i: &Inputs, fills: i64, reasons: &[Reason]) -> String {
    if !i.paper {
        // live mode is not the subject of this panel, but say so rather than mislead
        return "Live mode: this report counts the same stages, but live trading has its own limits.".into();
    }
    if i.killed {
        return "The kill switch is on, so nothing new opens. Press Resume trading.".into();
    }
    if !i.crypto_on {
        return "The Crypto market switch is off, so no new crypto positions open. Turn it on in the Stocks view (Markets).".into();
    }
    if !i.coins_feed {
        return "The new-coin feed is disconnected, so the bot sees no launches.".into();
    }
    // positions opened: whatever else went wrong for a moment (one 429, say), the bot is trading; the state list still shows it
    if fills > 0 {
        return format!("Working: {fills} paper position(s) opened in the last hour.");
    }
    if !i.trades_feed || i.trades_last_hour == 0 {
        return "No trade data has arrived in the last hour, so no coin can be scored. Check the node connection in Settings > Connections.".into();
    }
    if i.node_limited > 0 && i.node_limited_ago_s.is_some_and(|s| s < 900) {
        return "The node is refusing calls (429), usually because the Helius credits are used up. Coins cannot be checked on the chain, so none is bought. Check your Helius usage page, or wait for the daily reset.".into();
    }
    if i.level == 2 {
        return "The daily Helius budget is used up, so the bot only reads open positions. Raise the budget in Settings > Connections or wait until tomorrow.".into();
    }
    match reasons.first() {
        Some(r) => format!("No position opened in the last hour. The most common reason: {} ({} times).", r.text.to_lowercase(), r.count),
        None => "No position opened and nothing was blocked in the last hour: no coins have reached a decision yet.".into(),
    }
}

/// The text report to copy or screenshot. Keys never appear in it; the whole text is masked once more before it is returned.
pub fn report_text(d: &Diag, i: &Inputs) -> String {
    let mut s = String::new();
    s.push_str(&format!("Claude Trader diagnostics report{}\n", if i.version.is_empty() { String::new() } else { format!(" (version {})", i.version) }));
    s.push_str(&format!("Made: {}\nWindow: the last 60 minutes\n\n", crate::timefmt::iso_local(d.ts)));
    s.push_str(&format!("{}\n\n", d.headline));
    s.push_str("STATE\n");
    for it in &d.status {
        s.push_str(&format!("- {}: {}{}\n", it.name, if it.ok { "" } else { "PROBLEM: " }, it.text));
    }
    s.push_str(&format!("- Node address: {}\n\nWHAT HAPPENED TO THE COINS\n", crate::net::mask(&i.node)));
    for st in &d.stages {
        s.push_str(&format!("- {}: {}\n", st.label, st.count));
    }
    s.push_str("\nPER LANE (coins it wanted / positions it opened)\n");
    if d.lanes.is_empty() {
        s.push_str("- none\n");
    }
    for l in &d.lanes {
        s.push_str(&format!("- {}: {} / {}\n", l.lane, l.candidates, l.fills));
    }
    s.push_str("\nTOP REASONS COINS WERE STOPPED\n");
    if d.top_reasons.is_empty() {
        s.push_str("- none recorded\n");
    }
    for (k, r) in d.top_reasons.iter().enumerate() {
        s.push_str(&format!("{}. {} ({} times) [{}]\n", k + 1, r.text, r.count, r.code));
    }
    s.push_str("\nCredit numbers are estimates counted on this computer. No keys are included in this report.\n");
    crate::net::mask(&s)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::DecisionRow;

    fn dec(db: &Db, ts: i64, mint: &str, stage: &str, outcome: &str, reason: &str) {
        db.insert_decision(&DecisionRow { ts, mint: mint.into(), symbol: "S".into(), stage: stage.into(), outcome: outcome.into(), reason: reason.into(), detail: String::new(), verdict: String::new() });
    }

    fn healthy() -> Inputs {
        Inputs { version: "0.1.99".into(), crypto_on: true, paper: true, coins_feed: true, trades_feed: true, last_trade_ago_s: Some(2), trades_last_hour: 5000, watched: 40, node: "https://mainnet.helius-rpc.com/?api-key=SECRETKEY123456".into(), helius_key: true, node_ok: 900, learning_on: true, paper_unlimited: true, credits: 1000.0, budget: 25_000.0, ..Default::default() }
    }

    #[test]
    fn counts_the_last_hour_only_and_names_the_top_five_reasons_in_plain_words() {
        let db = Db::open(":memory:").unwrap();
        let now = 1_800_000_000_000i64;
        for k in 0..30 {
            db.upsert_token(&format!("M{k}"), now - 10_000 * k, "n", "s", "c", 30.0);
        }
        db.upsert_token("OLD", now - 2 * WINDOW_MS, "n", "s", "c", 30.0);
        for k in 0..8 {
            dec(&db, now - 1000 * k, &format!("M{k}"), "cheap-prefilter", "block", "COPYCAT");
        }
        for k in 0..5 {
            dec(&db, now - 1000 * k, &format!("M{k}"), "observation", "block", "LOW_SCORE");
        }
        for k in 0..3 {
            dec(&db, now - 1000 * k, &format!("M{k}"), "chain", "block", "UNDECIDED_MINT_ACCOUNT");
        }
        dec(&db, now - 2 * WINDOW_MS, "OLD", "chain", "block", "MINT_AUTHORITY");
        for r in ["A_ONE", "B_TWO", "C_THREE", "D_FOUR"] {
            dec(&db, now - 5, "Z", "risk-gate", "block", r);
        }
        let d = build(&db, now, &healthy());
        assert_eq!(d.stages[0].count, 30, "the old coin is not counted");
        assert_eq!(d.top_reasons.len(), 5);
        assert_eq!(d.top_reasons[0].code, "COPYCAT");
        assert!(d.top_reasons[0].text.contains("almost the same"), "{:?}", d.top_reasons[0]);
        assert!(d.top_reasons.iter().all(|r| r.code != "MINT_AUTHORITY"), "outside the window");
        assert!(d.top_reasons.iter().any(|r| r.code == "UNDECIDED_MINT_ACCOUNT" && r.text.contains("busy or refusing")));
        assert_eq!(plain_reason("SOME_NEW_CODE"), "SOME_NEW_CODE");
    }

    #[test]
    fn the_headline_names_the_switch_or_the_connection_that_stops_everything() {
        let db = Db::open(":memory:").unwrap();
        let now = 1_800_000_000_000i64;
        let mut i = healthy();
        i.crypto_on = false;
        assert!(build(&db, now, &i).headline.contains("Crypto market switch is off"));
        i = healthy();
        i.killed = true;
        assert!(build(&db, now, &i).headline.contains("kill switch"));
        i = healthy();
        i.trades_feed = false;
        assert!(build(&db, now, &i).headline.contains("No trade data"));
        i = healthy();
        i.node_limited = 40;
        i.node_limited_ago_s = Some(30);
        let d = build(&db, now, &i);
        assert!(d.headline.contains("429") && d.status.iter().any(|s| s.name == "Node" && !s.ok), "{}", d.headline);
        i = healthy();
        i.level = 2;
        assert!(build(&db, now, &i).headline.contains("budget is used up"));
        assert!(build(&db, now, &healthy()).headline.contains("no coins have reached a decision"));
    }

    #[test]
    fn a_fill_makes_it_a_working_hour_and_the_report_never_holds_a_key() {
        let db = Db::open(":memory:").unwrap();
        let now = 1_800_000_000_000i64;
        db.with_conn(|c| c.execute("INSERT INTO positions(lane,mint,symbol,state,kind,entry_ms,size_sol) VALUES('explorer','M','S','OPEN','trade',?,0.1)", [now - 1000]).unwrap());
        dec(&db, now - 500, "M", "lane:explorer", "pass", "");
        let mut i = healthy();
        // one refused call a moment ago does not turn an hour with fills into "none is bought"
        i.node_limited = 1;
        i.node_limited_ago_s = Some(10);
        let d = build(&db, now, &i);
        assert!(d.headline.starts_with("Working: 1 paper position"), "{}", d.headline);
        assert_eq!(d.lanes[0].lane, "explorer");
        assert_eq!((d.lanes[0].candidates, d.lanes[0].fills), (1, 1));
        let text = report_text(&d, &i);
        assert!(!text.contains("SECRETKEY123456"), "{text}");
        assert!(text.contains("Claude Trader diagnostics report") && text.contains("STATE") && text.contains("TOP REASONS"));
    }
}
