//! SQLite storage: decisions (every pass/block with stage + reason), creators (blacklist), tokens seen.

use crate::curve::FeeBreakdown;
use crate::events::ReasonCount;
use crate::position::{PosState, Position};
use rusqlite::{params, Connection};
use std::sync::Mutex;

/// Real counts for the dashboard's "Why no trades" card.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FunnelCounts {
    pub seen: u32,
    pub blocked: u32,
    pub blocked_reasons: Vec<ReasonCount>,
    pub scored: u32,
    pub scored_no_trades: u32,
    pub best_score: f64,
    pub best_symbol: String,
    pub best_blocked_by: Vec<ReasonCount>,
    pub picked: u32,
    pub bought: u32,
    pub rug_fallback_passed: u32,
    pub rug_fallback_blocked: u32,
}

pub struct Db {
    conn: Mutex<Connection>,
}

/// One schema step. Steps run in order, each once, and PRAGMA user_version records the last one that finished.
/// Never edit or reorder a released step: add a new one at the end. Each step must be safe to run on a database
/// that already has its change (databases made before versioning existed are stamped as version 0).
type Migration = fn(&Connection) -> rusqlite::Result<()>;

fn has_column(c: &Connection, table: &str, col: &str) -> rusqlite::Result<bool> {
    let mut st = c.prepare(&format!("PRAGMA table_info({table})"))?;
    let names = st.query_map([], |r| r.get::<_, String>(1))?;
    for n in names {
        if n? == col {
            return Ok(true);
        }
    }
    Ok(false)
}

fn add_column_if_missing(c: &Connection, table: &str, col: &str, decl: &str) -> rusqlite::Result<()> {
    if !has_column(c, table, col)? {
        c.execute(&format!("ALTER TABLE {table} ADD COLUMN {col} {decl}"), [])?;
    }
    Ok(())
}

const MIGRATIONS: &[Migration] = &[
    // 1: the creator fee and the saved exit plan were added to positions after the first release
    |c| {
        add_column_if_missing(c, "positions", "fee_creator", "REAL")?;
        add_column_if_missing(c, "positions", "plan", "TEXT")
    },
    // 2: the stock venue (paper only): its own trades, exit comparison rows and news with what the price did after
    |c| {
        c.execute_batch(
            "CREATE TABLE IF NOT EXISTS stock_trades(
                id INTEGER PRIMARY KEY AUTOINCREMENT, lane TEXT NOT NULL, symbol TEXT NOT NULL, shares REAL NOT NULL,
                entry_ms INTEGER NOT NULL, entry_px REAL NOT NULL, stop REAL, target REAL, trail REAL, time_stop_ms INTEGER,
                swing INTEGER NOT NULL DEFAULT 0, state TEXT NOT NULL, exit_ms INTEGER, exit_px REAL, fees REAL, pnl REAL, ret REAL,
                reason TEXT, why TEXT, features TEXT);
             CREATE INDEX IF NOT EXISTS stock_trades_state ON stock_trades(state, lane);
             CREATE TABLE IF NOT EXISTS stock_twins(
                id INTEGER PRIMARY KEY AUTOINCREMENT, parent INTEGER, lane TEXT NOT NULL, exit TEXT NOT NULL, symbol TEXT, ts INTEGER NOT NULL, ret REAL, pnl REAL);
             CREATE TABLE IF NOT EXISTS stock_news(
                id TEXT PRIMARY KEY, ts INTEGER NOT NULL, source TEXT, symbols TEXT, headline TEXT, url TEXT, score REAL, class TEXT,
                px0 REAL, ret5 REAL, ret15 REAL, ret60 REAL);
             CREATE INDEX IF NOT EXISTS stock_news_ts ON stock_news(ts);
             CREATE TABLE IF NOT EXISTS learning_notes(id INTEGER PRIMARY KEY AUTOINCREMENT, ts INTEGER, kind TEXT, text TEXT, source_url TEXT, mint TEXT);",
        )
    },
];

/// Latest schema version this build knows.
pub const SCHEMA_VERSION: i64 = MIGRATIONS.len() as i64;

fn migrate(conn: &Connection) -> Result<(), String> {
    let cur: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0)).map_err(|e| format!("db version: {e}"))?;
    if cur > SCHEMA_VERSION {
        return Err(format!("db was made by a newer version of the app (schema {cur}, this build knows {SCHEMA_VERSION}); update the app"));
    }
    for (i, step) in MIGRATIONS.iter().enumerate().skip(cur as usize) {
        let v = i as i64 + 1;
        conn.execute_batch("BEGIN IMMEDIATE").map_err(|e| format!("db migrate {v}: {e}"))?;
        let r = step(conn).and_then(|_| conn.execute_batch(&format!("PRAGMA user_version={v}")));
        match r {
            Ok(()) => conn.execute_batch("COMMIT").map_err(|e| format!("db migrate {v}: {e}"))?,
            Err(e) => {
                let _ = conn.execute_batch("ROLLBACK");
                return Err(format!("db migrate {v}: {e}"));
            }
        }
    }
    Ok(())
}

/// SQL aggregates of a lane's closed trades (nothing loaded).
#[derive(Debug, Clone, Default)]
pub struct LaneAgg {
    pub trades: u32,
    pub wins: u32,
    pub win_sum: f64,
    pub loss_sum: f64,
    pub total_pnl: f64,
    pub best: f64,
    pub worst: f64,
    pub first_ms: i64,
    pub fees: f64,
    pub failed_buys: u32,
    pub failed_cost: f64,
}

#[derive(Debug, Clone)]
pub struct DecisionRow {
    pub ts: i64,
    pub mint: String,
    pub symbol: String,
    pub stage: String,
    pub outcome: String,
    pub reason: String,
    pub detail: String,
    pub verdict: String,
}

impl Db {
    pub fn open(path: &str) -> Result<Db, String> {
        let conn = if path == ":memory:" { Connection::open_in_memory() } else { Connection::open(path) }
            .map_err(|e| format!("db open: {e}"))?;
        conn.execute_batch(
            "PRAGMA auto_vacuum=INCREMENTAL;
             PRAGMA journal_mode=WAL;
             PRAGMA synchronous=NORMAL;
             PRAGMA cache_size=-8192;
             PRAGMA wal_autocheckpoint=1000;
             PRAGMA journal_size_limit=33554432;
             CREATE TABLE IF NOT EXISTS decisions(
                id INTEGER PRIMARY KEY AUTOINCREMENT, ts INTEGER NOT NULL, mint TEXT NOT NULL, symbol TEXT,
                stage TEXT NOT NULL, outcome TEXT NOT NULL, reason TEXT NOT NULL, detail TEXT, verdict TEXT);
             CREATE INDEX IF NOT EXISTS decisions_ts ON decisions(ts);
             CREATE INDEX IF NOT EXISTS decisions_mint ON decisions(mint);
             CREATE TABLE IF NOT EXISTS creators(
                wallet TEXT PRIMARY KEY, blacklisted INTEGER NOT NULL DEFAULT 0, reason TEXT, ts INTEGER);
             CREATE TABLE IF NOT EXISTS tokens_seen(
                mint TEXT PRIMARY KEY, ts INTEGER NOT NULL, name TEXT, symbol TEXT, creator TEXT,
                mcap_sol REAL, trending INTEGER NOT NULL DEFAULT 0);
             CREATE TABLE IF NOT EXISTS positions(
                id INTEGER PRIMARY KEY AUTOINCREMENT, lane TEXT NOT NULL, mint TEXT NOT NULL, symbol TEXT, creator TEXT, curve TEXT,
                state TEXT NOT NULL, kind TEXT NOT NULL DEFAULT 'trade', entry_ms INTEGER NOT NULL, size_sol REAL, entry_price REAL,
                entry_mcap_usd REAL, sol_usd REAL, tokens_initial REAL, tokens_remaining REAL, realized_sol REAL, gross_exit_sol REAL,
                tokens_sold REAL, fee_pump_fun REAL, fee_pump_portal REAL, fee_tx REAL, fee_priority REAL, fee_jito REAL, fee_creator REAL,
                buy_fixed_sol REAL, failed_sol REAL, peak_price REAL, tranches_done INTEGER, soft_since_ms INTEGER, taper_done INTEGER,
                last_price REAL, sell_fails INTEGER, exit_ms INTEGER, exit_reason TEXT, stages TEXT, pnl_sol REAL, pnl_pct REAL, slippage_pct REAL);
             CREATE INDEX IF NOT EXISTS positions_state ON positions(state);
             CREATE INDEX IF NOT EXISTS positions_mint ON positions(mint);
             CREATE INDEX IF NOT EXISTS positions_lane_exit ON positions(lane, state, exit_ms);
             CREATE INDEX IF NOT EXISTS positions_lane_entry ON positions(lane, entry_ms);
             CREATE TABLE IF NOT EXISTS kv(k TEXT PRIMARY KEY, v TEXT);
             CREATE TABLE IF NOT EXISTS scores(
                id INTEGER PRIMARY KEY AUTOINCREMENT, ts INTEGER NOT NULL, mint TEXT NOT NULL, symbol TEXT, score REAL NOT NULL,
                picked INTEGER NOT NULL, gates TEXT, trades INTEGER NOT NULL DEFAULT 0, buyers INTEGER NOT NULL DEFAULT 0);
             CREATE INDEX IF NOT EXISTS scores_ts ON scores(ts);
             CREATE TABLE IF NOT EXISTS funders(
                wallet TEXT PRIMARY KEY, funder TEXT NOT NULL DEFAULT '', funded_ms INTEGER NOT NULL DEFAULT 0,
                lamports INTEGER NOT NULL DEFAULT 0, checked_ms INTEGER NOT NULL, status TEXT NOT NULL);
             CREATE INDEX IF NOT EXISTS funders_funder ON funders(funder);
             CREATE TABLE IF NOT EXISTS launch_outcomes(
                mint TEXT PRIMARY KEY, creator TEXT NOT NULL, ts INTEGER NOT NULL, dead INTEGER NOT NULL,
                peak_mcap REAL, end_mcap REAL, buyers INTEGER);
             CREATE INDEX IF NOT EXISTS launch_outcomes_creator ON launch_outcomes(creator);
             CREATE TABLE IF NOT EXISTS fill_drift(
                id INTEGER PRIMARY KEY AUTOINCREMENT, lane TEXT NOT NULL, mint TEXT NOT NULL, symbol TEXT, signal_ms INTEGER NOT NULL,
                size_sol REAL, p0 REAL NOT NULL DEFAULT 0, p1 REAL NOT NULL DEFAULT 0, p25 REAL NOT NULL DEFAULT 0);
             CREATE INDEX IF NOT EXISTS fill_drift_lane ON fill_drift(lane);
             CREATE TABLE IF NOT EXISTS alloc_trades(
                pos_id INTEGER PRIMARY KEY, lane TEXT NOT NULL, mint TEXT NOT NULL, mode TEXT NOT NULL DEFAULT '', ts INTEGER NOT NULL,
                pnl_sol REAL NOT NULL, ret REAL NOT NULL);
             CREATE INDEX IF NOT EXISTS alloc_trades_lane ON alloc_trades(lane);
             CREATE TABLE IF NOT EXISTS twin_trades(
                id INTEGER PRIMARY KEY AUTOINCREMENT, pos_id INTEGER NOT NULL, lane TEXT NOT NULL, mint TEXT NOT NULL, variant TEXT NOT NULL,
                entry_ms INTEGER NOT NULL, exit_ms INTEGER NOT NULL, size_sol REAL NOT NULL, pnl_sol REAL NOT NULL, ret REAL NOT NULL,
                reason TEXT NOT NULL DEFAULT '', truncated INTEGER NOT NULL DEFAULT 0);
             CREATE INDEX IF NOT EXISTS twin_trades_exit ON twin_trades(exit_ms);
             CREATE TABLE IF NOT EXISTS alloc_entries(
                pos_id INTEGER PRIMARY KEY, lane TEXT NOT NULL, mint TEXT NOT NULL, ts INTEGER NOT NULL);
             CREATE INDEX IF NOT EXISTS alloc_entries_ts ON alloc_entries(ts);
             CREATE TABLE IF NOT EXISTS dep_launches(
                mint TEXT PRIMARY KEY, creator TEXT NOT NULL, ts INTEGER NOT NULL, bonded_ts INTEGER NOT NULL DEFAULT 0);
             CREATE INDEX IF NOT EXISTS dep_launches_creator ON dep_launches(creator, ts);
             CREATE INDEX IF NOT EXISTS dep_launches_ts ON dep_launches(ts);
             CREATE TABLE IF NOT EXISTS dep_grads(mint TEXT PRIMARY KEY, ts INTEGER NOT NULL);
             CREATE INDEX IF NOT EXISTS dep_grads_ts ON dep_grads(ts);
             CREATE TABLE IF NOT EXISTS block0_obs(
                mint TEXT PRIMARY KEY, ts INTEGER NOT NULL, day TEXT NOT NULL, create_slot INTEGER NOT NULL DEFAULT 0,
                first_buy_slot INTEGER NOT NULL DEFAULT 0, block0_wallets INTEGER NOT NULL DEFAULT 0, block0_supply_pct REAL NOT NULL DEFAULT 0,
                known_slot INTEGER NOT NULL DEFAULT 0);
             CREATE INDEX IF NOT EXISTS block0_obs_day ON block0_obs(day);",
        )
        .map_err(|e| format!("db schema: {e}"))?;
        migrate(&conn)?;
        Ok(Db { conn: Mutex::new(conn) })
    }

    /// Hourly upkeep. Old rows of the high-volume tables go (decisions, scores, coin sightings, fill drift, near misses, learning-mode
    /// notes and the stored entry features of learning trades), free pages are given back a little at a time, and once a week the file is
    /// rebuilt (VACUUM) when no position is open. Positions and the learning journal are never pruned. Returns rows removed.
    pub fn housekeeping(&self, now: i64, retention_days: u32, explorer_style: &str) -> usize {
        let cutoff = now - retention_days as i64 * 86_400_000;
        let mut removed = 0usize;
        {
            let c = self.conn.lock().unwrap();
            for (sql, arg) in [
                ("DELETE FROM decisions WHERE ts < ?", cutoff),
                ("DELETE FROM scores WHERE ts < ?", cutoff),
                ("DELETE FROM tokens_seen WHERE ts < ?", cutoff),
                ("DELETE FROM fill_drift WHERE signal_ms < ?", cutoff),
                ("DELETE FROM alloc_entries WHERE ts < ?", now - 14 * 86_400_000),
                ("DELETE FROM learning_notes WHERE kind IN ('learning-mode-refit') AND ts < ?", cutoff),
                ("DELETE FROM near_misses WHERE ts < ?", cutoff),
                // small lookup and history tables that otherwise only grow: wallet funding lookups are re-fetched when missing, launch
                // outcomes feed a creator's recent record, the allocator weighs recent trades. Blacklisted creators are never removed.
                ("DELETE FROM funders WHERE checked_ms < ?", now - 60 * 86_400_000),
                ("DELETE FROM launch_outcomes WHERE ts < ?", now - 90 * 86_400_000),
                ("DELETE FROM creators WHERE blacklisted=0 AND COALESCE(ts,0) < ?", now - 90 * 86_400_000),
                ("DELETE FROM alloc_trades WHERE ts < ?", now - 180 * 86_400_000),
                ("DELETE FROM twin_trades WHERE exit_ms < ?", now - crate::twins::KEEP_DAYS * 86_400_000),
                ("DELETE FROM twin_trades WHERE id <= (SELECT COALESCE(MAX(id),0) FROM twin_trades) - ?", crate::twins::KEEP_ROWS),
                // X Monitor tables are append-only; nothing reads past a month (a missing table just returns an error that is ignored)
                ("DELETE FROM x_results WHERE ts < ?", now - 30 * 86_400_000),
                ("DELETE FROM x_follow WHERE ts < ?", now - 30 * 86_400_000),
                ("DELETE FROM x_coins WHERE ts < ?", now - 30 * 86_400_000),
                ("DELETE FROM x_handles WHERE ts < ?", now - 180 * 86_400_000), // handle history is kept longer (rename detection)
            ] {
                removed += c.execute(sql, params![arg]).unwrap_or(0);
            }
            removed += c.execute("DELETE FROM trade_features WHERE position_id IN (SELECT tf.position_id FROM trade_features tf JOIN positions p ON p.id=tf.position_id WHERE p.lane=? AND p.entry_ms < ?)", params![explorer_style, cutoff]).unwrap_or(0);
            let _ = c.execute_batch("PRAGMA incremental_vacuum(400); PRAGMA wal_checkpoint(PASSIVE);");
        }
        let last = self.kv_get("db.vacuum_ms").and_then(|v| v.parse::<i64>().ok()).unwrap_or(0);
        if now - last > 30 * 86_400_000 && self.position_open_count() == 0 {
            self.kv_set("db.vacuum_ms", &now.to_string());
            if last > 0 {
                let c = self.conn.lock().unwrap();
                let _ = c.execute_batch("PRAGMA auto_vacuum=INCREMENTAL; VACUUM; PRAGMA wal_checkpoint(TRUNCATE);");
            }
        }
        removed
    }

    fn position_open_count(&self) -> i64 {
        let c = self.conn.lock().unwrap();
        c.query_row("SELECT COUNT(*) FROM positions WHERE state IN ('BUYING','OPEN','SELLING')", [], |r| r.get(0)).unwrap_or(0)
    }

    /// Size of the database file in bytes (page count times page size; 0 for an in-memory database).
    pub fn size_bytes(&self) -> u64 {
        let c = self.conn.lock().unwrap();
        let pages: i64 = c.query_row("PRAGMA page_count", [], |r| r.get(0)).unwrap_or(0);
        let size: i64 = c.query_row("PRAGMA page_size", [], |r| r.get(0)).unwrap_or(4096);
        (pages.max(0) as u64) * size.max(0) as u64
    }

    /// Run `f` with the connection (used by the learning journal for its own tables).
    pub fn with_conn<R>(&self, f: impl FnOnce(&Connection) -> R) -> R {
        let c = self.conn.lock().unwrap();
        f(&c)
    }

    /// Exit twins of one closed position, in one transaction.
    pub fn insert_twin_rows(&self, rows: &[crate::twins::TwinRow]) {
        let mut c = self.conn.lock().unwrap();
        let Ok(tx) = c.transaction() else { return };
        for r in rows {
            let _ = tx.execute(
                "INSERT INTO twin_trades(pos_id,lane,mint,variant,entry_ms,exit_ms,size_sol,pnl_sol,ret,reason,truncated) VALUES(?,?,?,?,?,?,?,?,?,?,?)",
                params![r.pos_id, r.lane, r.mint, r.variant, r.entry_ms, r.exit_ms, r.size_sol, r.pnl_sol, r.ret, r.reason, r.truncated as i64],
            );
        }
        let _ = tx.commit();
    }

    pub fn twin_rows_since(&self, since_ms: i64) -> Vec<crate::twins::TwinRow> {
        self.with_conn(|c| {
            let Ok(mut st) = c.prepare("SELECT pos_id,lane,mint,variant,entry_ms,exit_ms,size_sol,pnl_sol,ret,reason,truncated FROM twin_trades WHERE exit_ms>=? ORDER BY exit_ms") else { return vec![] };
            st.query_map([since_ms], |r| {
                Ok(crate::twins::TwinRow { pos_id: r.get(0)?, lane: r.get(1)?, mint: r.get(2)?, variant: r.get(3)?, entry_ms: r.get(4)?, exit_ms: r.get(5)?, size_sol: r.get(6)?, pnl_sol: r.get(7)?, ret: r.get(8)?, reason: r.get(9)?, truncated: r.get::<_, i64>(10)? != 0 })
            })
            .map(|it| it.flatten().collect())
            .unwrap_or_default()
        })
    }

    /// Drop twin rows older than `days` and keep at most `keep_rows` of the newest. Returns how many went.
    pub fn prune_twins(&self, now_ms: i64, days: i64, keep_rows: i64) -> usize {
        self.with_conn(|c| {
            let a = c.execute("DELETE FROM twin_trades WHERE exit_ms < ?", params![now_ms - days * 86_400_000]).unwrap_or(0);
            let b = c.execute("DELETE FROM twin_trades WHERE id <= (SELECT COALESCE(MAX(id),0) FROM twin_trades) - ?", params![keep_rows]).unwrap_or(0);
            a + b
        })
    }

    pub fn insert_decision(&self, d: &DecisionRow) {
        let c = self.conn.lock().unwrap();
        let _ = c.execute(
            "INSERT INTO decisions(ts,mint,symbol,stage,outcome,reason,detail,verdict) VALUES(?,?,?,?,?,?,?,?)",
            params![d.ts, d.mint, d.symbol, d.stage, d.outcome, d.reason, d.detail, d.verdict],
        );
    }

    /// One scored coin (end of the 60 s watch). `gates` are the plain labels of every entry gate that failed.
    pub fn insert_score(&self, ts: i64, mint: &str, symbol: &str, score: f64, picked: bool, gates: &[String], trades: u32, buyers: u32) {
        let c = self.conn.lock().unwrap();
        let _ = c.execute(
            "INSERT INTO scores(ts,mint,symbol,score,picked,gates,trades,buyers) VALUES(?,?,?,?,?,?,?,?)",
            params![ts, mint, symbol, score, picked as i64, gates.join("|"), trades, buyers],
        );
    }

    /// Paper trades opened since `since_ms`, per lane: (lane, trades, newest entry time).
    pub fn trades_by_lane_since(&self, since_ms: i64) -> Vec<(String, u32, i64)> {
        let c = self.conn.lock().unwrap();
        let Ok(mut st) = c.prepare("SELECT lane, COUNT(*), MAX(entry_ms) FROM positions WHERE kind='trade' AND entry_ms>=? GROUP BY lane ORDER BY lane") else { return vec![] };
        st.query_map(params![since_ms], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?.max(0) as u32, r.get::<_, Option<i64>>(2)?.unwrap_or(0)))).map(|it| it.flatten().collect()).unwrap_or_default()
    }

    /// The newest entry time of a lane (0 when it never traded).
    pub fn last_trade_ms(&self, lane: &str) -> i64 {
        let c = self.conn.lock().unwrap();
        c.query_row("SELECT COALESCE(MAX(entry_ms),0) FROM positions WHERE kind='trade' AND lane=?", params![lane], |r| r.get(0)).unwrap_or(0)
    }

    /// What stopped the strategy lanes since `since_ms`: (lane, reason code, detail text, count). A lane decision is one row per coin and lane;
    /// the risk gate rows carry the lane in front of the detail as "[lane] ...". The detail is cut to 200 characters.
    pub fn lane_block_rows(&self, since_ms: i64) -> Vec<(String, String, String, u32)> {
        let c = self.conn.lock().unwrap();
        let mut out = vec![];
        if let Ok(mut st) = c.prepare("SELECT substr(stage,6), COALESCE(reason,''), substr(COALESCE(detail,''),1,200), COUNT(*) FROM decisions WHERE ts>=? AND stage LIKE 'lane:%' AND outcome='block' GROUP BY stage, reason, substr(detail,1,200)") {
            if let Ok(rows) = st.query_map(params![since_ms], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, i64>(3)?.max(0) as u32))) {
                out.extend(rows.flatten());
            }
        }
        if let Ok(mut st) = c.prepare("SELECT COALESCE(reason,''), substr(COALESCE(detail,''),1,200), COUNT(*) FROM decisions WHERE ts>=? AND stage='risk-gate' AND outcome='block' GROUP BY reason, substr(detail,1,200)") {
            if let Ok(rows) = st.query_map(params![since_ms], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?.max(0) as u32))) {
                for (reason, detail, n) in rows.flatten() {
                    // "[lane] text"
                    if let Some(rest) = detail.strip_prefix('[') {
                        if let Some((lane, text)) = rest.split_once("] ") {
                            out.push((lane.to_string(), reason, text.to_string(), n));
                        }
                    }
                }
            }
        }
        out
    }

    /// The gates that stopped coins the main (momentum) lane scored but did not pick, since `since_ms`: (gate list joined with "|", count).
    pub fn momentum_gate_rows(&self, since_ms: i64) -> Vec<(String, u32)> {
        let c = self.conn.lock().unwrap();
        let Ok(mut st) = c.prepare("SELECT COALESCE(gates,''), COUNT(*) FROM scores WHERE ts>=? AND picked=0 GROUP BY gates") else { return vec![] };
        st.query_map(params![since_ms], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?.max(0) as u32))).map(|it| it.flatten().collect()).unwrap_or_default()
    }

    /// Where coins dropped off since `since_ms`, from real rows only (SPEC 9, "Why no trades").
    pub fn funnel(&self, since_ms: i64, top_n: u32) -> FunnelCounts {
        let c = self.conn.lock().unwrap();
        let n = |sql: &str| -> u32 { c.query_row(sql, params![since_ms], |r| r.get::<_, i64>(0)).unwrap_or(0).max(0) as u32 };
        let shield = "stage IN ('cheap-prefilter','chain','rugcheck','rugcheck-fallback','launch-grade') AND outcome='block'";
        let seen = n("SELECT COUNT(*) FROM tokens_seen WHERE ts>=?");
        let blocked = n(&format!("SELECT COUNT(DISTINCT mint) FROM decisions WHERE ts>=? AND {shield}"));
        let scored = n("SELECT COUNT(*) FROM scores WHERE ts>=?");
        let scored_no_trades = n("SELECT COUNT(*) FROM scores WHERE ts>=? AND trades=0");
        let picked = n("SELECT COUNT(*) FROM scores WHERE ts>=? AND picked=1");
        let bought = n("SELECT COUNT(*) FROM positions WHERE entry_ms>=? AND kind='trade'");
        let rug_fb_pass = n("SELECT COUNT(DISTINCT mint) FROM decisions WHERE ts>=? AND stage='rugcheck-fallback' AND outcome='pass'");
        let rug_fb_block = n("SELECT COUNT(DISTINCT mint) FROM decisions WHERE ts>=? AND stage='rugcheck-fallback' AND outcome='block'");
        let mut blocked_reasons = vec![];
        if let Ok(mut st) = c.prepare(&format!("SELECT reason, COUNT(DISTINCT mint) FROM decisions WHERE ts>=? AND {shield} GROUP BY reason ORDER BY COUNT(DISTINCT mint) DESC, reason LIMIT 8")) {
            if let Ok(rows) = st.query_map(params![since_ms], |r| Ok(ReasonCount { reason: r.get(0)?, count: r.get(1)? })) {
                blocked_reasons = rows.flatten().collect();
            }
        }
        let best: Option<(f64, String)> = c
            .query_row("SELECT score, COALESCE(symbol,'') FROM scores WHERE ts>=? ORDER BY score DESC, id DESC LIMIT 1", params![since_ms], |r| Ok((r.get(0)?, r.get(1)?)))
            .ok();
        // which gates stopped the highest-scoring coins that were not picked
        let mut gate_counts: std::collections::BTreeMap<String, u32> = Default::default();
        if let Ok(mut st) = c.prepare("SELECT COALESCE(gates,''), picked FROM scores WHERE ts>=? ORDER BY score DESC, id DESC LIMIT ?") {
            if let Ok(rows) = st.query_map(params![since_ms, top_n], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))) {
                for (g, picked) in rows.flatten() {
                    if picked == 0 {
                        for label in g.split('|').filter(|x| !x.is_empty()) {
                            *gate_counts.entry(label.to_string()).or_default() += 1;
                        }
                    }
                }
            }
        }
        let mut best_blocked_by: Vec<ReasonCount> = gate_counts.into_iter().map(|(reason, count)| ReasonCount { reason, count }).collect();
        best_blocked_by.sort_by(|a, b| b.count.cmp(&a.count).then(a.reason.cmp(&b.reason)));
        FunnelCounts {
            seen,
            blocked,
            blocked_reasons,
            scored,
            scored_no_trades,
            best_score: best.as_ref().map(|b| b.0).unwrap_or(0.0),
            best_symbol: best.map(|b| b.1).unwrap_or_default(),
            best_blocked_by,
            picked,
            bought,
            rug_fallback_passed: rug_fb_pass,
            rug_fallback_blocked: rug_fb_block,
        }
    }

    pub fn upsert_token(&self, mint: &str, ts: i64, name: &str, symbol: &str, creator: &str, mcap_sol: f64) {
        let c = self.conn.lock().unwrap();
        let _ = c.execute(
            "INSERT OR IGNORE INTO tokens_seen(mint,ts,name,symbol,creator,mcap_sol) VALUES(?,?,?,?,?,?)",
            params![mint, ts, name, symbol, creator, mcap_sol],
        );
    }

    /// The symbol we stored for a coin (empty when unknown).
    pub fn token_symbol(&self, mint: &str) -> String {
        let c = self.conn.lock().unwrap();
        c.query_row("SELECT COALESCE(symbol,'') FROM tokens_seen WHERE mint=?", params![mint], |r| r.get::<_, String>(0)).unwrap_or_default()
    }

    /// Mark a token as "seen trending" (it passed Scam Shield or its market cap cleared the feed minimum).
    pub fn mark_trending(&self, mint: &str) {
        let c = self.conn.lock().unwrap();
        let _ = c.execute("UPDATE tokens_seen SET trending=1 WHERE mint=?", params![mint]);
    }

    /// (name, symbol) of tokens seen trending since `since_ms`.
    pub fn trending_names(&self, since_ms: i64) -> Vec<(String, String)> {
        let c = self.conn.lock().unwrap();
        let mut st = match c.prepare("SELECT name, symbol FROM tokens_seen WHERE trending=1 AND ts>=?") {
            Ok(s) => s,
            Err(_) => return vec![],
        };
        st.query_map(params![since_ms], |r| Ok((r.get::<_, String>(0).unwrap_or_default(), r.get::<_, String>(1).unwrap_or_default())))
            .map(|it| it.flatten().collect())
            .unwrap_or_default()
    }

    /// Fill drift (SPEC 6d): a signal's price at 0 s, written now; the 1 s and 2.5 s prices are added by `fill_drift_set`.
    pub fn fill_drift_start(&self, lane: &str, mint: &str, symbol: &str, signal_ms: i64, size_sol: f64, p0: f64) -> i64 {
        let c = self.conn.lock().unwrap();
        let _ = c.execute("INSERT INTO fill_drift(lane,mint,symbol,signal_ms,size_sol,p0) VALUES(?,?,?,?,?,?)", params![lane, mint, symbol, signal_ms, size_sol, p0]);
        c.last_insert_rowid()
    }

    /// `which` is 1 (price 1 s after the signal) or 25 (2.5 s after).
    pub fn fill_drift_set(&self, id: i64, which: u8, price: f64) {
        let col = if which == 1 { "p1" } else { "p25" };
        let c = self.conn.lock().unwrap();
        let _ = c.execute(&format!("UPDATE fill_drift SET {col}=? WHERE id=?"), params![price, id]);
    }

    /// (signals measured, mean drift at 1 s in percent, mean drift at 2.5 s in percent) for a lane. Positive = the price moved against
    /// a buyer. Only signals with all three prices count.
    pub fn fill_drift_summary(&self, lane: &str) -> (u32, f64, f64) {
        let c = self.conn.lock().unwrap();
        let Ok(mut st) = c.prepare("SELECT p0,p1,p25 FROM fill_drift WHERE lane=? AND p0>0 AND p1>0 AND p25>0") else { return (0, 0.0, 0.0) };
        let rows: Vec<(f64, f64, f64)> = st.query_map(params![lane], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).map(|it| it.flatten().collect()).unwrap_or_default();
        if rows.is_empty() {
            return (0, 0.0, 0.0);
        }
        let n = rows.len() as f64;
        let d1 = rows.iter().map(|r| crate::strategies::drift_pct(r.0, r.1)).sum::<f64>() / n;
        let d25 = rows.iter().map(|r| crate::strategies::drift_pct(r.0, r.2)).sum::<f64>() / n;
        (rows.len() as u32, d1, d25)
    }

    pub fn blacklist_creator(&self, wallet: &str, reason: &str, ts: i64) {
        let c = self.conn.lock().unwrap();
        let _ = c.execute(
            "INSERT INTO creators(wallet,blacklisted,reason,ts) VALUES(?,1,?,?)
             ON CONFLICT(wallet) DO UPDATE SET blacklisted=1, reason=excluded.reason, ts=excluded.ts",
            params![wallet, reason, ts],
        );
    }

    pub fn blacklist_reason(&self, wallet: &str) -> Option<String> {
        let c = self.conn.lock().unwrap();
        c.query_row("SELECT reason FROM creators WHERE wallet=? AND blacklisted=1", params![wallet], |r| r.get::<_, Option<String>>(0))
            .ok()
            .map(|r| r.unwrap_or_default())
    }

    /// (checked tokens, blocked tokens, passed tokens, blocks by reason) since `since_ms`.
    /// A token counts as blocked once if any of its decisions is a block, otherwise as passed.
    pub fn summary(&self, since_ms: i64) -> (u32, u32, u32, Vec<ReasonCount>) {
        let c = self.conn.lock().unwrap();
        let checked: u32 = c
            .query_row("SELECT COUNT(DISTINCT mint) FROM decisions WHERE ts>=? AND stage NOT IN ('observation','x-monitor','sprint','funder') AND stage NOT LIKE 'lane%'", params![since_ms], |r| r.get(0))
            .unwrap_or(0);
        let blocked: u32 = c
            .query_row("SELECT COUNT(DISTINCT mint) FROM decisions WHERE ts>=? AND stage NOT IN ('observation','x-monitor','sprint','funder') AND stage NOT LIKE 'lane%' AND outcome='block'", params![since_ms], |r| r.get(0))
            .unwrap_or(0);
        let mut by = vec![];
        if let Ok(mut st) = c.prepare(
            "SELECT reason, COUNT(*) FROM decisions WHERE ts>=? AND stage NOT IN ('observation','x-monitor','sprint','funder') AND stage NOT LIKE 'lane%' AND outcome='block' GROUP BY reason ORDER BY COUNT(*) DESC",
        ) {
            if let Ok(rows) = st.query_map(params![since_ms], |r| Ok(ReasonCount { reason: r.get(0)?, count: r.get(1)? })) {
                by = rows.flatten().collect();
            }
        }
        (checked, blocked, checked.saturating_sub(blocked), by)
    }

    /// Single-number query for the end-of-run counters.
    pub fn scalar(&self, sql: &str) -> i64 {
        self.conn.lock().unwrap().query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap_or(0)
    }

    pub fn kv_get(&self, k: &str) -> Option<String> {
        let c = self.conn.lock().unwrap();
        c.query_row("SELECT v FROM kv WHERE k=?", params![k], |r| r.get::<_, String>(0)).ok()
    }

    pub fn kv_set(&self, k: &str, v: &str) {
        let c = self.conn.lock().unwrap();
        let _ = c.execute("INSERT INTO kv(k,v) VALUES(?,?) ON CONFLICT(k) DO UPDATE SET v=excluded.v", params![k, v]);
    }

    /// Kill switch state: the kv key holds the time it was switched on. Survives restarts.
    pub fn killed_at(&self) -> Option<i64> {
        self.kv_get("killed").and_then(|v| v.parse::<i64>().ok()).filter(|t| *t > 0)
    }

    pub fn kv_del(&self, k: &str) {
        let c = self.conn.lock().unwrap();
        let _ = c.execute("DELETE FROM kv WHERE k=?", params![k]);
    }

    /// Insert a new position row (state BUYING is written BEFORE the paper buy) and return its id.
    /// Inserts the row and returns its id (0 when the INSERT failed; nothing is overwritten then). The INSERT and the rowid read
    /// happen under ONE lock: last_insert_rowid is per connection, so another thread inserting in between would hand back its id.
    pub fn insert_position(&self, p: &Position) -> i64 {
        let id = {
            let c = self.conn.lock().unwrap();
            match c.execute(
                "INSERT INTO positions(lane,mint,symbol,creator,curve,state,kind,entry_ms,size_sol,sol_usd) VALUES(?,?,?,?,?,?,?,?,?,?)",
                params![p.lane, p.mint, p.symbol, p.creator, p.curve, p.state.as_str(), p.kind, p.entry_ms, p.size_sol, p.sol_usd],
            ) {
                Ok(_) => c.last_insert_rowid(),
                Err(e) => {
                    eprintln!("db: insert position failed ({} {}): {e}", p.lane, p.mint);
                    return 0;
                }
            }
        };
        let mut q = p.clone();
        q.id = id;
        self.save_position(&q);
        id
    }

    pub fn save_position(&self, p: &Position) {
        let c = self.conn.lock().unwrap();
        let stages = serde_json::to_string(&p.stages).unwrap_or_else(|_| "[]".into());
        let _ = c.execute(
            "UPDATE positions SET lane=?,mint=?,symbol=?,creator=?,curve=?,state=?,kind=?,entry_ms=?,size_sol=?,entry_price=?,entry_mcap_usd=?,sol_usd=?,
             tokens_initial=?,tokens_remaining=?,realized_sol=?,gross_exit_sol=?,tokens_sold=?,fee_pump_fun=?,fee_pump_portal=?,fee_tx=?,fee_priority=?,fee_jito=?,
             buy_fixed_sol=?,failed_sol=?,peak_price=?,tranches_done=?,soft_since_ms=?,taper_done=?,last_price=?,sell_fails=?,exit_ms=?,exit_reason=?,stages=?,
             pnl_sol=?,pnl_pct=?,slippage_pct=?,fee_creator=?,plan=? WHERE id=?",
            params![
                p.lane, p.mint, p.symbol, p.creator, p.curve, p.state.as_str(), p.kind, p.entry_ms, p.size_sol, p.entry_price, p.entry_mcap_usd, p.sol_usd,
                p.tokens_initial, p.tokens_remaining, p.realized_sol, p.gross_exit_sol, p.tokens_sold, p.fees.pump_fun, p.fees.pump_portal, p.fees.tx,
                p.fees.priority, p.fees.jito, p.buy_fixed_sol, p.failed_sol, p.peak_price, p.tranches_done, p.soft_since_ms, p.taper_done as i64,
                p.last_price, p.sell_fails, p.exit_ms, p.exit_reason, stages, p.pnl_sol, p.pnl_pct, p.slippage_pct, p.fees.creator, p.plan.as_ref().and_then(|x| serde_json::to_string(x).ok()), p.id
            ],
        );
    }

    fn query_positions(&self, where_sql: &str, args: &[&dyn rusqlite::ToSql]) -> Vec<Position> {
        let c = self.conn.lock().unwrap();
        let sql = format!(
            "SELECT id,lane,mint,symbol,creator,curve,state,kind,entry_ms,size_sol,entry_price,entry_mcap_usd,sol_usd,tokens_initial,tokens_remaining,realized_sol,
             gross_exit_sol,tokens_sold,fee_pump_fun,fee_pump_portal,fee_tx,fee_priority,fee_jito,buy_fixed_sol,failed_sol,peak_price,tranches_done,soft_since_ms,
             taper_done,last_price,sell_fails,exit_ms,exit_reason,stages,pnl_sol,pnl_pct,slippage_pct,fee_creator,plan FROM positions WHERE {where_sql}"
        );
        let Ok(mut st) = c.prepare(&sql) else { return vec![] };
        let rows = st.query_map(args, |r| {
            let row_id = r.get::<_, i64>(0).unwrap_or(-1);
            let decode = |r: &rusqlite::Row| -> rusqlite::Result<Position> {
            let f = |i: usize| r.get::<_, Option<f64>>(i).map(|v| v.unwrap_or(0.0));
            let stages: String = r.get::<_, Option<String>>(33)?.unwrap_or_default();
            Ok(Position {
                id: r.get(0)?,
                lane: r.get(1)?,
                mint: r.get(2)?,
                symbol: r.get::<_, Option<String>>(3)?.unwrap_or_default(),
                creator: r.get::<_, Option<String>>(4)?.unwrap_or_default(),
                curve: r.get::<_, Option<String>>(5)?.unwrap_or_default(),
                state: PosState::parse(&r.get::<_, String>(6)?),
                kind: r.get::<_, Option<String>>(7)?.unwrap_or_else(|| "trade".into()),
                entry_ms: r.get::<_, Option<i64>>(8)?.unwrap_or(0),
                size_sol: f(9)?,
                entry_price: f(10)?,
                entry_mcap_usd: f(11)?,
                sol_usd: f(12)?,
                tokens_initial: f(13)?,
                tokens_remaining: f(14)?,
                realized_sol: f(15)?,
                gross_exit_sol: f(16)?,
                tokens_sold: f(17)?,
                fees: FeeBreakdown { pump_fun: f(18)?, pump_portal: f(19)?, tx: f(20)?, priority: f(21)?, jito: f(22)?, creator: f(37)? },
                buy_fixed_sol: f(23)?,
                failed_sol: f(24)?,
                peak_price: f(25)?,
                tranches_done: r.get::<_, Option<u32>>(26)?.unwrap_or(0),
                soft_since_ms: r.get(27)?,
                taper_done: r.get::<_, Option<i64>>(28)?.unwrap_or(0) != 0,
                last_price: f(29)?,
                sell_fails: r.get::<_, Option<u32>>(30)?.unwrap_or(0),
                exit_ms: r.get(31)?,
                exit_reason: r.get::<_, Option<String>>(32)?.unwrap_or_default(),
                stages: serde_json::from_str(&stages).unwrap_or_default(),
                pnl_sol: f(34)?,
                pnl_pct: f(35)?,
                slippage_pct: f(36)?,
                plan: r.get::<_, Option<String>>(38)?.and_then(|j| serde_json::from_str(&j).ok()),
            })
            };
            Ok(decode(r).map_err(|e| (row_id, e.to_string())))
        });
        let Ok(rows) = rows else { return vec![] };
        let mut out = vec![];
        for it in rows {
            match it {
                Ok(Ok(p)) => out.push(p),
                // a row that cannot be decoded must never vanish silently (an OPEN position would be orphaned)
                Ok(Err((id, why))) => eprintln!("db: positions row {id} could not be read and was skipped: {why}"),
                Err(e) => eprintln!("db: positions read error: {e}"),
            }
        }
        out
    }

    /// Positions that must be managed after a restart: OPEN or SELLING (a SELLING row means the engine died
    /// mid-sell; paper sells are all-or-nothing in the DB, so it is resumed as OPEN by the caller).
    pub fn load_live_positions(&self) -> Vec<Position> {
        self.query_positions("state IN ('OPEN','SELLING') ORDER BY id", &[])
    }

    /// Rows left in BUYING by a crash before the fill was recorded.
    pub fn load_buying_positions(&self) -> Vec<Position> {
        self.query_positions("state='BUYING' ORDER BY id", &[])
    }

    /// Closed rows of a lane in order of exit (real trades only unless `with_failed`).
    pub fn load_closed(&self, lane: &str, with_failed: bool) -> Vec<Position> {
        let w = if with_failed { "lane=? AND state='CLOSED' ORDER BY exit_ms,id" } else { "lane=? AND state='CLOSED' AND kind='trade' ORDER BY exit_ms,id" };
        self.query_positions(w, &[&lane])
    }

    /// Closed rows of a lane that exited at or after `since_ms`.
    pub fn load_closed_since(&self, lane: &str, since_ms: i64) -> Vec<Position> {
        self.query_positions("lane=? AND state='CLOSED' AND COALESCE(exit_ms,entry_ms)>=? ORDER BY exit_ms,id", &[&lane, &since_ms])
    }

    /// Net P/L of a lane's closed trades that exited before `before_ms` (one SUM, nothing loaded).
    pub fn pnl_sum_before(&self, lane: &str, before_ms: i64) -> f64 {
        let c = self.conn.lock().unwrap();
        c.query_row("SELECT COALESCE(SUM(CASE WHEN kind='trade' THEN pnl_sol ELSE 0 END),0) - COALESCE(SUM(CASE WHEN kind!='trade' THEN failed_sol ELSE 0 END),0) FROM positions WHERE lane=? AND state='CLOSED' AND COALESCE(exit_ms,entry_ms)<?", params![lane, before_ms], |r| r.get::<_, f64>(0)).unwrap_or(0.0)
    }

    /// Aggregates of one lane's closed real trades without loading them: (trades, wins, sum of wins, sum of losses, total P/L, best, worst,
    /// first entry ms, fees paid, failed buys, failed cost).
    /// (closed rows, newest closed row id, sum of their P&L) of a lane: a cheap fingerprint that changes whenever a position closes.
    pub fn closed_fingerprint(&self, lane: &str) -> (i64, i64, f64) {
        let c = self.conn.lock().unwrap();
        c.query_row("SELECT COUNT(*), COALESCE(MAX(id),0), COALESCE(SUM(pnl_sol),0) FROM positions WHERE lane=? AND state='CLOSED'", params![lane], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap_or((0, 0, 0.0))
    }

    pub fn lane_aggregate(&self, lane: &str) -> LaneAgg {
        let c = self.conn.lock().unwrap();
        let mut a = LaneAgg::default();
        let _ = c.query_row(
            "SELECT COUNT(*), COALESCE(SUM(pnl_sol>0),0), COALESCE(SUM(CASE WHEN pnl_sol>0 THEN pnl_sol ELSE 0 END),0), COALESCE(SUM(CASE WHEN pnl_sol<=0 THEN pnl_sol ELSE 0 END),0), COALESCE(SUM(pnl_sol),0), COALESCE(MAX(pnl_sol),0), COALESCE(MIN(pnl_sol),0), COALESCE(MIN(entry_ms),0),
             COALESCE(SUM(COALESCE(fee_pump_fun,0)+COALESCE(fee_pump_portal,0)+COALESCE(fee_tx,0)+COALESCE(fee_priority,0)+COALESCE(fee_jito,0)+COALESCE(fee_creator,0)),0)
             FROM positions WHERE lane=? AND state='CLOSED' AND kind='trade'",
            params![lane],
            |r| {
                a.trades = r.get::<_, i64>(0)?.max(0) as u32;
                a.wins = r.get::<_, i64>(1)?.max(0) as u32;
                a.win_sum = r.get(2)?;
                a.loss_sum = r.get(3)?;
                a.total_pnl = r.get(4)?;
                a.best = r.get(5)?;
                a.worst = r.get(6)?;
                a.first_ms = r.get(7)?;
                a.fees = r.get(8)?;
                Ok(())
            },
        );
        let _ = c.query_row("SELECT COUNT(*), COALESCE(SUM(failed_sol),0) FROM positions WHERE lane=? AND state='CLOSED' AND kind!='trade'", params![lane], |r| {
            a.failed_buys = r.get::<_, i64>(0)?.max(0) as u32;
            a.failed_cost = r.get(1)?;
            Ok(())
        });
        a
    }

    /// Today's closed trades of a lane: (trades, net P/L).
    pub fn lane_closed_between(&self, lane: &str, from_ms: i64, to_ms: i64) -> (u32, f64) {
        let c = self.conn.lock().unwrap();
        c.query_row("SELECT COUNT(*), COALESCE(SUM(pnl_sol),0) FROM positions WHERE lane=? AND state='CLOSED' AND kind='trade' AND exit_ms>=? AND exit_ms<?", params![lane, from_ms, to_ms], |r| Ok((r.get::<_, i64>(0)?.max(0) as u32, r.get::<_, f64>(1)?))).unwrap_or((0, 0.0))
    }

    /// The net P/L of a lane's last `n` closed trades, oldest first: (exit ms, pnl).
    pub fn lane_last_pnls(&self, lane: &str, n: u32) -> Vec<(i64, f64)> {
        let c = self.conn.lock().unwrap();
        let Ok(mut st) = c.prepare("SELECT COALESCE(exit_ms,entry_ms), pnl_sol FROM positions WHERE lane=? AND state='CLOSED' AND kind='trade' ORDER BY exit_ms DESC, id DESC LIMIT ?") else { return vec![] };
        let mut v: Vec<(i64, f64)> = st.query_map(params![lane, n], |r| Ok((r.get(0)?, r.get(1)?))).map(|it| it.flatten().collect()).unwrap_or_default();
        v.reverse();
        v
    }

    /// Every closed real trade, any lane, oldest exit first (the Obsidian vault backfill reads this).
    pub fn closed_trades_all(&self) -> Vec<Position> {
        self.query_positions("state='CLOSED' AND kind='trade' ORDER BY exit_ms,id", &[])
    }

    const REAL_LANES_SQL: &'static str = "lane!='shadow' AND lane NOT LIKE 'shadow-%' AND lane!=?";

    /// Closed real trades of the lanes that count toward the totals (no shadow tests, no learning lane), oldest exit first.
    pub fn closed_trades_real(&self) -> Vec<Position> {
        let ex = crate::learning::explorer_style();
        self.query_positions(&format!("state='CLOSED' AND kind='trade' AND {} ORDER BY exit_ms,id", Self::REAL_LANES_SQL), &[&ex])
    }

    /// Same, only those that finished in `[from_ms, to_ms)` (the local-day window of a summary).
    pub fn closed_trades_real_between(&self, from_ms: i64, to_ms: i64) -> Vec<Position> {
        let ex = crate::learning::explorer_style();
        self.query_positions(
            &format!("state='CLOSED' AND kind='trade' AND {} AND COALESCE(exit_ms,entry_ms)>=? AND COALESCE(exit_ms,entry_ms)<? ORDER BY exit_ms,id", Self::REAL_LANES_SQL),
            &[&ex, &from_ms, &to_ms],
        )
    }

    /// Every closed real trade of one coin (any lane), oldest exit first.
    pub fn closed_trades_of_mint(&self, mint: &str) -> Vec<Position> {
        self.query_positions("state='CLOSED' AND kind='trade' AND mint=? ORDER BY exit_ms,id", &[&mint])
    }

    /// How many closed real trades there are (any lane).
    pub fn closed_trades_count(&self) -> usize {
        let c = self.conn.lock().unwrap();
        c.query_row("SELECT COUNT(*) FROM positions WHERE state='CLOSED' AND kind='trade'", [], |r| r.get::<_, i64>(0)).unwrap_or(0).max(0) as usize
    }

    /// Scam Shield decisions of one coin, oldest first (observation rows left out).
    pub fn decisions_for_mint(&self, mint: &str) -> Vec<DecisionRow> {
        let c = self.conn.lock().unwrap();
        let Ok(mut st) = c.prepare("SELECT ts,mint,COALESCE(symbol,''),stage,outcome,reason,COALESCE(detail,''),COALESCE(verdict,'') FROM decisions WHERE mint=? AND stage!='observation' ORDER BY id") else { return vec![] };
        st.query_map(params![mint], |r| Ok(DecisionRow { ts: r.get(0)?, mint: r.get(1)?, symbol: r.get(2)?, stage: r.get(3)?, outcome: r.get(4)?, reason: r.get(5)?, detail: r.get(6)?, verdict: r.get(7)? }))
            .map(|it| it.flatten().collect())
            .unwrap_or_default()
    }

    /// Real counts for one local day window `[from_ms, to_ms)`: (coins seen, coins blocked by Scam Shield, scored, picked, bought).
    pub fn day_counts(&self, from_ms: i64, to_ms: i64) -> (u32, u32, u32, u32, u32) {
        let c = self.conn.lock().unwrap();
        let n = |sql: &str| -> u32 { c.query_row(sql, params![from_ms, to_ms], |r| r.get::<_, i64>(0)).unwrap_or(0).max(0) as u32 };
        (
            n("SELECT COUNT(*) FROM tokens_seen WHERE ts>=? AND ts<?"),
            n("SELECT COUNT(DISTINCT mint) FROM decisions WHERE ts>=? AND ts<? AND stage IN ('cheap-prefilter','chain','rugcheck','rugcheck-fallback') AND outcome='block'"),
            n("SELECT COUNT(*) FROM scores WHERE ts>=? AND ts<?"),
            n("SELECT COUNT(*) FROM scores WHERE ts>=? AND ts<? AND picked=1"),
            n("SELECT COUNT(*) FROM positions WHERE entry_ms>=? AND entry_ms<? AND kind='trade'"),
        )
    }

    /// Coins with a decision of this reason code between two times (the Days note counts MAYHEM_MODE and NON_SOL_QUOTE skips).
    pub fn reason_count(&self, from_ms: i64, to_ms: i64, reason: &str) -> u32 {
        let c = self.conn.lock().unwrap();
        c.query_row("SELECT COUNT(DISTINCT mint) FROM decisions WHERE ts>=? AND ts<? AND reason=?", params![from_ms, to_ms, reason], |r| r.get::<_, i64>(0)).unwrap_or(0).max(0) as u32
    }

    pub fn token_name(&self, mint: &str) -> Option<(String, String, String, i64)> {
        let c = self.conn.lock().unwrap();
        c.query_row("SELECT COALESCE(name,''),COALESCE(symbol,''),COALESCE(creator,''),ts FROM tokens_seen WHERE mint=?", params![mint], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).ok()
    }

    pub fn position_by_id(&self, id: i64) -> Option<Position> {
        self.query_positions("id=?", &[&id]).into_iter().next()
    }

    pub fn mint_has_position(&self, mint: &str) -> bool {
        let c = self.conn.lock().unwrap();
        c.query_row("SELECT COUNT(*) FROM positions WHERE mint=?", params![mint], |r| r.get::<_, i64>(0)).unwrap_or(0) > 0
    }

    /// Latest Scam Shield decision for a coin, newest first: (symbol, stage, outcome, reason, detail, verdict).
    pub fn latest_decision(&self, mint: &str) -> Option<(String, String, String, String, String, String)> {
        let c = self.conn.lock().unwrap();
        c.query_row(
            "SELECT COALESCE(symbol,''),stage,outcome,reason,COALESCE(detail,''),COALESCE(verdict,'') FROM decisions WHERE mint=? ORDER BY (outcome='block') DESC, id DESC LIMIT 1",
            params![mint],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
        )
        .ok()
    }

    /// True while a position in this coin is open or being sold.
    pub fn mint_is_held(&self, mint: &str) -> bool {
        let c = self.conn.lock().unwrap();
        c.query_row("SELECT COUNT(*) FROM positions WHERE mint=? AND state IN ('OPEN','SELLING','BUYING')", params![mint], |r| r.get::<_, i64>(0)).unwrap_or(0) > 0
    }

    /// Number of position rows ever written (tests use it to prove a check opened nothing).
    pub fn position_count(&self) -> i64 {
        let c = self.conn.lock().unwrap();
        c.query_row("SELECT COUNT(*) FROM positions", [], |r| r.get(0)).unwrap_or(0)
    }

    // ------------------------------------------------------------ creator funder chain (SPEC 7c)

    /// A cached funder lookup: (funder wallet, when it was funded, when we looked, status). Status: `ok` (funder known),
    /// `none` (no incoming transfer found), `old` (the creator wallet is not new, not judged), `error` (lookup failed).
    pub fn funder_get(&self, wallet: &str) -> Option<(String, i64, i64, String)> {
        let c = self.conn.lock().unwrap();
        c.query_row("SELECT funder, funded_ms, checked_ms, status FROM funders WHERE wallet=?", params![wallet], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).ok()
    }

    pub fn funder_put(&self, wallet: &str, funder: &str, funded_ms: i64, lamports: u64, checked_ms: i64, status: &str) {
        let c = self.conn.lock().unwrap();
        let _ = c.execute(
            "INSERT INTO funders(wallet,funder,funded_ms,lamports,checked_ms,status) VALUES(?,?,?,?,?,?)
             ON CONFLICT(wallet) DO UPDATE SET funder=excluded.funder, funded_ms=excluded.funded_ms, lamports=excluded.lamports, checked_ms=excluded.checked_ms, status=excluded.status",
            params![wallet, funder, funded_ms, lamports as i64, checked_ms, status],
        );
    }

    /// Wallets (creators we looked up) that this funder funded.
    pub fn wallets_funded_by(&self, funder: &str) -> Vec<String> {
        let c = self.conn.lock().unwrap();
        let Ok(mut st) = c.prepare("SELECT wallet FROM funders WHERE funder=? AND status='ok'") else { return vec![] };
        st.query_map(params![funder], |r| r.get::<_, String>(0)).map(|it| it.flatten().collect()).unwrap_or_default()
    }

    /// One observed launch and whether it died (see `funder::launch_died`). Coins that were blocked before the watch have no outcome.
    pub fn outcome_put(&self, mint: &str, creator: &str, ts: i64, dead: bool, peak_mcap: f64, end_mcap: f64, buyers: u32) {
        let c = self.conn.lock().unwrap();
        let _ = c.execute(
            "INSERT OR REPLACE INTO launch_outcomes(mint,creator,ts,dead,peak_mcap,end_mcap,buyers) VALUES(?,?,?,?,?,?,?)",
            params![mint, creator, ts, dead as i64, peak_mcap, end_mcap, buyers],
        );
    }

    /// (launches with a recorded outcome, how many died) for a creator wallet.
    pub fn creator_outcomes(&self, creator: &str) -> (u32, u32) {
        let c = self.conn.lock().unwrap();
        c.query_row("SELECT COUNT(*), COALESCE(SUM(dead),0) FROM launch_outcomes WHERE creator=?", params![creator], |r| Ok((r.get::<_, i64>(0)? as u32, r.get::<_, i64>(1)? as u32))).unwrap_or((0, 0))
    }

    pub fn decision_count(&self) -> u32 {
        let c = self.conn.lock().unwrap();
        c.query_row("SELECT COUNT(*) FROM decisions", [], |r| r.get(0)).unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(mint: &str, outcome: &str, reason: &str) -> DecisionRow {
        DecisionRow { ts: 1000, mint: mint.into(), symbol: "S".into(), stage: "chain".into(), outcome: outcome.into(), reason: reason.into(), detail: "d".into(), verdict: "HIGH".into() }
    }

    fn pos(lane: &str, mint: &str) -> Position {
        Position::new_buying(lane, mint, "S", "C", "CV", 0.1, 1000, 150.0)
    }

    #[test]
    fn concurrent_inserts_each_get_their_own_row_id() {
        let db = std::sync::Arc::new(Db::open(":memory:").unwrap());
        let mut hs = vec![];
        for t in 0..8 {
            let db = db.clone();
            hs.push(std::thread::spawn(move || {
                (0..40).map(|i| (db.insert_position(&pos(&format!("lane{t}"), &format!("m{t}-{i}"))), format!("m{t}-{i}"))).collect::<Vec<_>>()
            }));
        }
        let mut seen = std::collections::HashSet::new();
        for h in hs {
            for (id, mint) in h.join().unwrap() {
                assert!(id > 0 && seen.insert(id), "id {id} handed out twice");
                assert_eq!(db.position_by_id(id).unwrap().mint, mint, "the row of id {id} belongs to another insert");
            }
        }
    }

    #[test]
    fn a_failed_insert_returns_zero_and_overwrites_nothing() {
        let db = Db::open(":memory:").unwrap();
        let id = db.insert_position(&pos("a", "KEEP"));
        assert!(id > 0);
        db.conn.lock().unwrap().execute_batch("CREATE TRIGGER no_ins BEFORE INSERT ON positions BEGIN SELECT RAISE(ABORT,'nope'); END;").unwrap();
        assert_eq!(db.insert_position(&pos("b", "NEW")), 0);
        assert_eq!(db.position_by_id(id).unwrap().mint, "KEEP");
    }

    #[test]
    fn housekeeping_prunes_the_append_only_x_monitor_tables() {
        let db = Db::open(":memory:").unwrap();
        let now = 400 * 86_400_000i64;
        db.with_conn(|c| {
            c.execute_batch(
                "CREATE TABLE x_results(rkey TEXT PRIMARY KEY, ts INTEGER NOT NULL, state TEXT, json TEXT);
                 CREATE TABLE x_follow(id INTEGER PRIMARY KEY AUTOINCREMENT, rest_id TEXT, ts INTEGER NOT NULL);
                 CREATE TABLE x_coins(mint TEXT PRIMARY KEY, ts INTEGER NOT NULL);
                 CREATE TABLE x_handles(rest_id TEXT, handle TEXT, ts INTEGER NOT NULL);
                 INSERT INTO x_results VALUES('old',1000,'ok','{}'),('new',399*86400000,'ok','{}');
                 INSERT INTO x_follow(rest_id,ts) VALUES('a',1000),('b',399*86400000);
                 INSERT INTO x_coins VALUES('m1',1000),('m2',399*86400000);
                 INSERT INTO x_handles VALUES('a','h',1000),('a','h2',399*86400000);",
            )
            .unwrap();
        });
        assert!(db.housekeeping(now, 14, "explorer") >= 4);
        let n = |t: &str| db.with_conn(|c| c.query_row(&format!("SELECT COUNT(*) FROM {t}"), [], |r| r.get::<_, i64>(0)).unwrap());
        assert_eq!((n("x_results"), n("x_follow"), n("x_coins"), n("x_handles")), (1, 1, 1, 1));
    }

    #[test]
    fn housekeeping_prunes_lookup_tables_but_keeps_blacklisted_creators() {
        let db = Db::open(":memory:").unwrap();
        let day = 86_400_000i64;
        let now = 400 * day;
        db.with_conn(|c| {
            c.execute_batch(&format!(
                "INSERT INTO creators(wallet,blacklisted,reason,ts) VALUES('badOld',1,'rug',1000),('okOld',0,'',1000),('okNew',0,'',{});
                 INSERT INTO funders(wallet,funder,funded_ms,lamports,checked_ms,status) VALUES('wOld','f',0,0,1000,'ok'),('wNew','f',0,0,{},'ok');
                 INSERT INTO launch_outcomes(mint,creator,ts,dead) VALUES('mOld','c',1000,1),('mNew','c',{},0);
                 INSERT INTO alloc_trades(pos_id,lane,mint,ts,pnl_sol,ret) VALUES(1,'l','m',1000,0.1,0.1),(2,'l','m',{},0.1,0.1);",
                399 * day, 399 * day, 399 * day, 399 * day
            ))
            .unwrap();
        });
        db.housekeeping(now, 14, "explorer");
        let n = |t: &str| db.with_conn(|c| c.query_row(&format!("SELECT COUNT(*) FROM {t}"), [], |r| r.get::<_, i64>(0)).unwrap());
        assert_eq!((n("creators"), n("funders"), n("launch_outcomes"), n("alloc_trades")), (2, 1, 1, 1));
        assert_eq!(db.blacklist_reason("badOld").as_deref(), Some("rug"));
    }

    #[test]
    fn funnel_counts_where_coins_dropped_off_from_real_rows() {
        let db = Db::open(":memory:").unwrap();
        let t = 1_000_000i64;
        for m in ["A", "B", "C", "D", "E", "F"] {
            db.upsert_token(m, t, m, m, "cr", 28.0);
        }
        let row = |mint: &str, stage: &str, outcome: &str, reason: &str| DecisionRow { ts: t, mint: mint.into(), symbol: mint.into(), stage: stage.into(), outcome: outcome.into(), reason: reason.into(), detail: String::new(), verdict: String::new() };
        db.insert_decision(&row("A", "cheap-prefilter", "block", "NO_IMAGE"));
        db.insert_decision(&row("B", "chain", "block", "DEV_SNIPE"));
        db.insert_decision(&row("C", "rugcheck", "block", "RUGCHECK_DANGER"));
        db.insert_decision(&row("D", "chain", "pass", ""));
        db.insert_decision(&row("E", "chain", "pass", ""));
        db.insert_decision(&row("E", "rugcheck-fallback", "pass", ""));
        db.insert_decision(&row("F", "chain", "pass", ""));
        db.insert_decision(&row("F", "pre-buy", "block", "WASH_VOLUME")); // a pre-buy block is after scoring, not a shield drop
        db.insert_score(t, "D", "D", 12.5, false, &["Not enough SOL in the curve".into(), "Too few buyers in the last 30 s".into()], 0, 0);
        db.insert_score(t, "E", "E", 91.0, false, &["Not enough SOL in the curve".into()], 14, 9);
        db.insert_score(t, "F", "F", 88.0, true, &[], 20, 11);
        let f = db.funnel(0, 10);
        assert_eq!((f.seen, f.blocked, f.scored, f.scored_no_trades, f.picked), (6, 3, 3, 1, 1));
        assert_eq!(f.best_score, 91.0);
        assert_eq!(f.best_symbol, "E");
        assert_eq!(f.rug_fallback_passed, 1);
        assert_eq!(f.blocked_reasons.len(), 3);
        // the gates behind the best coins that were NOT picked
        assert_eq!(f.best_blocked_by[0], ReasonCount { reason: "Not enough SOL in the curve".into(), count: 2 });
        assert_eq!(f.best_blocked_by[1].count, 1);
        // a later day starts from zero
        assert_eq!(db.funnel(t + 1, 10), FunnelCounts::default());
    }

    #[test]
    fn decisions_and_summary() {
        let db = Db::open(":memory:").unwrap();
        db.insert_decision(&row("a", "block", "MINT_AUTHORITY"));
        db.insert_decision(&row("b", "pass", ""));
        db.insert_decision(&row("c", "block", "MINT_AUTHORITY"));
        db.insert_decision(&row("c", "block", "BUNDLE_BURST"));
        let (checked, blocked, passed, by) = db.summary(0);
        assert_eq!((checked, blocked, passed), (3, 2, 1));
        assert_eq!(by[0].reason, "MINT_AUTHORITY");
        assert_eq!(by[0].count, 2);
        assert_eq!(db.decision_count(), 4);
    }

    #[test]
    fn position_survives_a_restart_with_every_field() {
        let path = std::env::temp_dir().join(format!("ct-pos-{}.db", crate::rpc::now_ms()));
        let ps = path.to_str().unwrap();
        let mut p = Position::new_buying("momentum", "MINT", "TST", "CR", "CV", 0.1, 5000, 150.0);
        let id;
        {
            let db = Db::open(ps).unwrap();
            id = db.insert_position(&p);
            assert_eq!(db.load_buying_positions().len(), 1, "written before the buy");
            p.id = id;
            p.fill_buy(1.5e-7, 600_000.0, 8000.0, &FeeBreakdown { pump_fun: 0.00095, creator: 0.0003, pump_portal: 0.0005, tx: 0.000005, priority: 0.0005, jito: 0.0 }, 1.5).unwrap();
            p.tranches_done = 1;
            p.soft_since_ms = Some(77);
            db.save_position(&p);
        }
        let db = Db::open(ps).unwrap();
        assert!(db.load_buying_positions().is_empty());
        let l = db.load_live_positions();
        assert_eq!(l.len(), 1);
        let q = &l[0];
        assert_eq!((q.id, q.state, q.entry_price, q.tokens_remaining, q.tranches_done, q.soft_since_ms), (id, PosState::Open, 1.5e-7, 600_000.0, 1, Some(77)));
        assert!((q.fees.total() - p.fees.total()).abs() < 1e-15 && q.buy_fixed_sol == p.buy_fixed_sol);
        db.kv_set("a", "1");
        assert_eq!(db.kv_get("a").as_deref(), Some("1"));
        let _ = std::fs::remove_file(path);
    }

    /// The very first released schema (decisions, creators, tokens_seen) plus the M3 positions table, before the creator fee
    /// and plan columns existed. Reconstructed from the git history of this file.
    const OLDEST_SCHEMA: &str = "
        CREATE TABLE decisions(id INTEGER PRIMARY KEY AUTOINCREMENT, ts INTEGER NOT NULL, mint TEXT NOT NULL, symbol TEXT,
            stage TEXT NOT NULL, outcome TEXT NOT NULL, reason TEXT NOT NULL, detail TEXT, verdict TEXT);
        CREATE TABLE creators(wallet TEXT PRIMARY KEY, blacklisted INTEGER NOT NULL DEFAULT 0, reason TEXT, ts INTEGER);
        CREATE TABLE tokens_seen(mint TEXT PRIMARY KEY, ts INTEGER NOT NULL, name TEXT, symbol TEXT, creator TEXT,
            mcap_sol REAL, trending INTEGER NOT NULL DEFAULT 0);
        CREATE TABLE positions(
            id INTEGER PRIMARY KEY AUTOINCREMENT, lane TEXT NOT NULL, mint TEXT NOT NULL, symbol TEXT, creator TEXT, curve TEXT,
            state TEXT NOT NULL, kind TEXT NOT NULL DEFAULT 'trade', entry_ms INTEGER NOT NULL, size_sol REAL, entry_price REAL,
            entry_mcap_usd REAL, sol_usd REAL, tokens_initial REAL, tokens_remaining REAL, realized_sol REAL, gross_exit_sol REAL,
            tokens_sold REAL, fee_pump_fun REAL, fee_pump_portal REAL, fee_tx REAL, fee_priority REAL, fee_jito REAL,
            buy_fixed_sol REAL, failed_sol REAL, peak_price REAL, tranches_done INTEGER, soft_since_ms INTEGER, taper_done INTEGER,
            last_price REAL, sell_fails INTEGER, exit_ms INTEGER, exit_reason TEXT, stages TEXT, pnl_sol REAL, pnl_pct REAL, slippage_pct REAL);
        CREATE TABLE kv(k TEXT PRIMARY KEY, v TEXT);
        INSERT INTO decisions(ts,mint,symbol,stage,outcome,reason) VALUES(5,'mOld','OLD','chain','block','x');
        INSERT INTO creators(wallet,blacklisted,reason,ts) VALUES('wOld',1,'rug',9);
        INSERT INTO positions(lane,mint,state,entry_ms,size_sol,exit_reason,pnl_sol) VALUES('lane','mOld','CLOSED',100,0.5,'tp',0.07);
        INSERT INTO kv VALUES('keep','me');";

    #[test]
    fn oldest_schema_migrates_without_data_loss() {
        let path = std::env::temp_dir().join(format!("ct-old-{}-{}.db", std::process::id(), crate::rpc::now_ms()));
        let ps = path.to_str().unwrap();
        {
            let c = Connection::open(ps).unwrap();
            c.execute_batch(OLDEST_SCHEMA).unwrap();
            let v: i64 = c.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
            assert_eq!(v, 0);
        }
        {
            let db = Db::open(ps).unwrap();
            db.with_conn(|c| {
                let v: i64 = c.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
                assert_eq!(v, SCHEMA_VERSION);
                assert!(has_column(c, "positions", "fee_creator").unwrap());
                assert!(has_column(c, "positions", "plan").unwrap());
                let (n, pnl): (i64, f64) = c.query_row("SELECT COUNT(*), SUM(pnl_sol) FROM positions WHERE mint='mOld'", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
                assert_eq!((n, pnl), (1, 0.07));
                let d: i64 = c.query_row("SELECT COUNT(*) FROM decisions WHERE mint='mOld'", [], |r| r.get(0)).unwrap();
                assert_eq!(d, 1);
            });
            assert_eq!(db.blacklist_reason("wOld").as_deref(), Some("rug"));
            assert_eq!(db.kv_get("keep").as_deref(), Some("me"));
            // the migrated table still takes new rows
            let id = db.insert_position(&pos("lane", "mNew"));
            assert!(id > 0);
        }
        // opening again is a no-op
        let db = Db::open(ps).unwrap();
        assert_eq!(db.with_conn(|c| c.query_row::<i64, _, _>("SELECT COUNT(*) FROM positions", [], |r| r.get(0)).unwrap()), 2);
        drop(db);
        // a database from a newer build is refused rather than half-read
        {
            let c = Connection::open(ps).unwrap();
            c.execute_batch(&format!("PRAGMA user_version={}", SCHEMA_VERSION + 1)).unwrap();
        }
        assert!(Db::open(ps).is_err());
        for ext in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{ps}{ext}"));
        }
    }

    #[test]
    fn blacklist_roundtrip() {
        let db = Db::open(":memory:").unwrap();
        assert!(db.blacklist_reason("w1").is_none());
        db.blacklist_creator("w1", "fell 80% in 3 min", 5);
        assert_eq!(db.blacklist_reason("w1").unwrap(), "fell 80% in 3 min");
    }

    #[test]
    fn trending_only_marked() {
        let db = Db::open(":memory:").unwrap();
        db.upsert_token("m1", 100, "Moon Cat", "MCAT", "c", 30.0);
        db.upsert_token("m2", 100, "Other", "OTH", "c", 30.0);
        db.mark_trending("m1");
        let t = db.trending_names(0);
        assert_eq!(t, vec![("Moon Cat".to_string(), "MCAT".to_string())]);
    }
}
