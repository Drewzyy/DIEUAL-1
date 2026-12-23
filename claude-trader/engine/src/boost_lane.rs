//! Paper lane `post-grad-boost` (SPEC 6g). PAPER ONLY: no signing code, no key, one simulated ledger.
//!
//! Idea (theblock.co/post/409815, 2026-07-29, DOCUMENTED MECHANISM, no measured price outcome published): after a coin graduates to
//! PumpSwap, BOOST redirects about 20% of the migration liquidity into automatic market buys during the first 5 minutes, and the bought
//! tokens are burned. If that is still live, a buyer just before and during that window meets steady buy pressure. Bots probably front-run
//! it, the baselines disagree, and only July 2026 data exists, so this lane is a MEASUREMENT: off by default, and it trades only after the
//! detector below has seen the mechanism on coins we watched.
//!
//! Detector: for each migrated coin, for `detectSecs` after the migration, the recent transactions that touch the coin's mint are read
//! (`getSignaturesForAddress` on the mint, `getTransaction` jsonParsed, at most 10 per coin and one look every 15 s). A transaction counts as
//! a buy-and-burn when it succeeded inside the window, involves the PumpSwap or pump program, and burns tokens of that mint. The shape of
//! the parsed transaction is documented (the SPL token `burn` instruction), but WE HAVE NOT SEEN A REAL BOOST TRANSACTION, so the rule
//! is a heuristic that real data may prove too loose or too strict. Until `minObservations` different coins have shown one, the status
//! says "not observed" and the lane stays out, even when its switch is on.
//!
//! Prices: the migrated coin has no bonding curve, so the pool is read from DexScreener (pair, price in SOL, liquidity in SOL) every
//! `pollSecs` for held coins only. The live trade feed cannot follow the pool (it follows the bonding curve account); decoding PumpSwap pool
//! trades would need a pool address we do not derive here. Paper fills use constant-product math on the pool's SOL and token reserves
//! (reserves from liquidity and price), the PumpSwap fee, our PumpPortal fee and the fixed fees. DexScreener data lags by seconds, so the
//! fills are optimistic; every number is an upper bound. The result is a separate ledger (table `boost_paper`), shown in the Lab.

use crate::config::{Fees, PostGradBoost};
use crate::curve::FeeModel;
use crate::db::Db;
use crate::leaderboard::{self, Board, Point};
use async_trait::async_trait;
use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

pub const PUMP_PROGRAM: &str = "6EF8rrecthR5Dkzon8Nwu78hRvfCKubJ14M5uBEwF6P";
pub const PUMP_AMM_PROGRAM: &str = "pAMMBay6oceH9fJKBRHGP5D4bD4sWpmSwMn52FMfXEA";
const DETECT_EVERY_MS: i64 = 15_000;
const MAX_TX_PER_COIN: usize = 10;
const MAX_WATCHED: usize = 12;
/// The most price impact a paper buy may have on the pool.
const MAX_IMPACT_PCT: f64 = 3.0;

// ------------------------------------------------------------------ detecting the buy and burn (pure)

#[derive(Debug, Clone, PartialEq)]
pub struct BoostBuy {
    pub signature: String,
    pub burned_raw: f64,
    pub at_ms: i64,
}

fn account_keys(tx: &Value) -> Vec<String> {
    tx["transaction"]["message"]["accountKeys"]
        .as_array()
        .map(|a| a.iter().filter_map(|k| k.as_str().map(String::from).or_else(|| k["pubkey"].as_str().map(String::from))).collect())
        .unwrap_or_default()
}

fn burns_of<'a>(tx: &'a Value, mint: &str) -> Vec<&'a Value> {
    let mut out = vec![];
    let mut visit = |ix: &'a Value| {
        let t = ix["parsed"]["type"].as_str().unwrap_or("");
        if (t == "burn" || t == "burnChecked") && ix["parsed"]["info"]["mint"].as_str() == Some(mint) {
            out.push(ix);
        }
    };
    if let Some(a) = tx["transaction"]["message"]["instructions"].as_array() {
        a.iter().for_each(&mut visit);
    }
    if let Some(inner) = tx["meta"]["innerInstructions"].as_array() {
        for g in inner {
            if let Some(a) = g["instructions"].as_array() {
                a.iter().for_each(&mut visit);
            }
        }
    }
    out
}

fn raw_amount(ix: &Value) -> f64 {
    let i = &ix["parsed"]["info"];
    i["amount"].as_str().and_then(|s| s.parse::<f64>().ok()).or_else(|| i["tokenAmount"]["amount"].as_str().and_then(|s| s.parse::<f64>().ok())).or_else(|| i["amount"].as_f64()).unwrap_or(0.0)
}

/// Is this transaction a buy-and-burn of `mint` inside the window after its migration? The transaction must be a successful one,
/// inside `[migrated_ms - 2 s, migrated_ms + window_ms]`, involve the PumpSwap or pump program, and burn tokens of the mint.
pub fn parse_boost(tx: &Value, mint: &str, migrated_ms: i64, window_ms: i64) -> Option<BoostBuy> {
    if !tx["meta"]["err"].is_null() {
        return None;
    }
    let at_ms = tx["blockTime"].as_i64()? * 1000;
    if at_ms < migrated_ms - 2000 || at_ms > migrated_ms + window_ms {
        return None;
    }
    let keys = account_keys(tx);
    if !keys.iter().any(|k| k == PUMP_AMM_PROGRAM || k == PUMP_PROGRAM) {
        return None;
    }
    let burned: f64 = burns_of(tx, mint).iter().map(|ix| raw_amount(ix)).sum();
    if burned <= 0.0 {
        return None;
    }
    let sig = tx["transaction"]["signatures"].get(0).and_then(|s| s.as_str()).unwrap_or("").to_string();
    Some(BoostBuy { signature: sig, burned_raw: burned, at_ms })
}

// ------------------------------------------------------------------ the pool (pure maths and the DexScreener reading)

#[derive(Debug, Clone, PartialEq, Default)]
pub struct PoolState {
    pub pair: String,
    /// SOL per token.
    pub price: f64,
    /// SOL in the pool.
    pub quote_sol: f64,
}

impl PoolState {
    /// Constant-product reserves (SOL, tokens) from the quoted liquidity and price.
    pub fn reserves(&self) -> Option<(f64, f64)> {
        if self.price > 0.0 && self.quote_sol > 0.0 { Some((self.quote_sol, self.quote_sol / self.price)) } else { None }
    }
}

/// The PumpSwap pair from a DexScreener tokens answer. The shape is the one the API documents (`pairs[]` with `dexId`, `pairAddress`,
/// `priceNative`, `liquidity.quote`, `quoteToken.symbol`); we have not seen a real answer for a freshly migrated coin.
pub fn parse_dex(v: &Value) -> Option<PoolState> {
    let pairs = v["pairs"].as_array().or_else(|| v.as_array())?;
    pairs
        .iter()
        .filter(|p| p["dexId"].as_str().map(|d| d.to_lowercase().contains("pump")).unwrap_or(false))
        .filter(|p| matches!(p["quoteToken"]["symbol"].as_str(), Some("SOL") | Some("WSOL") | None))
        .filter_map(|p| {
            let price = p["priceNative"].as_str().and_then(|s| s.parse::<f64>().ok()).or_else(|| p["priceNative"].as_f64())?;
            let quote = p["liquidity"]["quote"].as_f64()?;
            Some(PoolState { pair: p["pairAddress"].as_str().unwrap_or("").to_string(), price, quote_sol: quote })
        })
        .filter(|s| s.price > 0.0 && s.quote_sol > 0.0)
        .max_by(|a, b| a.quote_sol.partial_cmp(&b.quote_sol).unwrap_or(std::cmp::Ordering::Equal))
}

/// A paper buy of `size_sol` against the pool: (tokens received, average price, price impact in percent). `pct` is the fee share of
/// the input; `fixed` the fixed SOL costs of the transaction.
pub fn amm_buy(x: f64, y: f64, size_sol: f64, pct: f64, fixed: f64) -> Option<(f64, f64, f64)> {
    let net = size_sol * (1.0 - pct / 100.0) - fixed;
    if x <= 0.0 || y <= 0.0 || net <= 0.0 {
        return None;
    }
    let tokens = y - x * y / (x + net);
    if tokens <= 0.0 {
        return None;
    }
    let spot = x / y;
    let avg = size_sol / tokens;
    let impact = ((x + net) / x).powi(2) - 1.0;
    let _ = spot;
    Some((tokens, avg, impact * 100.0))
}

/// SOL received (after fees) for selling `tokens` into the pool.
pub fn amm_sell(x: f64, y: f64, tokens: f64, pct: f64, fixed: f64) -> f64 {
    if x <= 0.0 || y <= 0.0 || tokens <= 0.0 {
        return 0.0;
    }
    let gross = x - x * y / (y + tokens);
    (gross * (1.0 - pct / 100.0) - fixed).max(0.0)
}

/// Why a paper position closes now, if it does.
pub fn exit_reason(entry_spot: f64, spot: f64, entry_ms: i64, now_ms: i64, cfg: &PostGradBoost) -> Option<&'static str> {
    if entry_spot > 0.0 && spot > 0.0 && spot <= entry_spot * (1.0 - cfg.stop_pct / 100.0) {
        return Some("stop");
    }
    if now_ms - entry_ms >= cfg.exit_after_secs as i64 * 1000 {
        return Some("time");
    }
    None
}

// ------------------------------------------------------------------ what the lane reads (swappable in tests)

#[async_trait]
pub trait Chain: Send + Sync {
    /// Signatures that touch the address, newest first.
    async fn signatures(&self, addr: &str, limit: u32) -> Result<Vec<String>, String>;
    async fn transaction(&self, sig: &str) -> Result<Value, String>;
}

#[async_trait]
pub trait Pools: Send + Sync {
    async fn pool(&self, mint: &str) -> Result<PoolState, String>;
}

pub struct RpcChain(pub Arc<crate::rpc::Rpc>);

#[async_trait]
impl Chain for RpcChain {
    async fn signatures(&self, addr: &str, limit: u32) -> Result<Vec<String>, String> {
        Ok(self.0.signatures(addr, limit).await?.into_iter().filter(|s| !s.2).map(|s| s.0).collect())
    }
    async fn transaction(&self, sig: &str) -> Result<Value, String> {
        self.0.call("getTransaction", serde_json::json!([sig, {"encoding":"jsonParsed","maxSupportedTransactionVersion":0,"commitment":"confirmed"}])).await
    }
}

pub struct DexPools;

#[async_trait]
impl Pools for DexPools {
    async fn pool(&self, mint: &str) -> Result<PoolState, String> {
        let url = format!("https://api.dexscreener.com/latest/dex/tokens/{mint}");
        let v: Value = crate::net::http_client().get(url).timeout(std::time::Duration::from_secs(4)).send().await.map_err(|e| format!("dexscreener: {e}"))?.json().await.map_err(|e| format!("dexscreener body: {e}"))?;
        parse_dex(&v).ok_or_else(|| "no PumpSwap pair for this coin yet".to_string())
    }
}

// ------------------------------------------------------------------ the lane

#[derive(Debug, Clone)]
struct Watch {
    symbol: String,
    migrated_ms: i64,
    last_detect_ms: i64,
    seen: HashSet<String>,
    fetched: usize,
    boosts: u32,
    tried_entry: bool,
}

#[derive(Debug, Clone)]
struct Open {
    id: i64,
    mint: String,
    entry_ms: i64,
    size_sol: f64,
    tokens: f64,
    entry_spot: f64,
}

pub struct BoostLane {
    cfg: PostGradBoost,
    fees: Fees,
    db: Arc<Db>,
    chain: Arc<dyn Chain>,
    pools: Arc<dyn Pools>,
    watch: Mutex<HashMap<String, Watch>>,
    open: Mutex<Vec<Open>>,
    last_poll: Mutex<HashMap<String, i64>>,
    on: std::sync::atomic::AtomicBool,
}

impl BoostLane {
    /// The lane's switch (Settings > Strategy Lab). Off means no new entries; open positions still close by their rules.
    pub fn on(&self) -> bool {
        self.on.load(std::sync::atomic::Ordering::Relaxed)
    }

    pub fn set_enabled(&self, v: bool) {
        self.on.store(v, std::sync::atomic::Ordering::Relaxed);
        self.db.kv_set("boost.enabled", if v { "1" } else { "0" });
    }

    pub fn new(cfg: PostGradBoost, fees: Fees, db: Arc<Db>, chain: Arc<dyn Chain>, pools: Arc<dyn Pools>) -> Arc<BoostLane> {
        let on = std::sync::atomic::AtomicBool::new(cfg.enabled);
        let lane = BoostLane { cfg, fees, db, chain, pools, watch: Default::default(), open: Default::default(), last_poll: Default::default(), on };
        lane.ensure_tables();
        lane.restore();
        Arc::new(lane)
    }

    fn ensure_tables(&self) {
        self.db.with_conn(|c| {
            let _ = c.execute_batch(
                "CREATE TABLE IF NOT EXISTS boost_watch(mint TEXT PRIMARY KEY, symbol TEXT, migrated_ms INTEGER NOT NULL, boosts INTEGER NOT NULL DEFAULT 0, burned_raw REAL NOT NULL DEFAULT 0);
                 CREATE TABLE IF NOT EXISTS boost_paper(id INTEGER PRIMARY KEY AUTOINCREMENT, mint TEXT NOT NULL, symbol TEXT, entry_ms INTEGER NOT NULL, size_sol REAL, tokens REAL, entry_spot REAL,
                    state TEXT NOT NULL, exit_ms INTEGER, exit_spot REAL, pnl_sol REAL, ret REAL, reason TEXT);",
            );
        });
    }

    fn restore(&self) {
        let rows: Vec<Open> = self.db.with_conn(|c| {
            let Ok(mut st) = c.prepare("SELECT id, mint, entry_ms, size_sol, tokens, entry_spot FROM boost_paper WHERE state='open'") else { return vec![] };
            st.query_map([], |r| Ok(Open { id: r.get(0)?, mint: r.get(1)?, entry_ms: r.get(2)?, size_sol: r.get(3)?, tokens: r.get(4)?, entry_spot: r.get(5)? })).map(|it| it.flatten().collect()).unwrap_or_default()
        });
        *self.open.lock().unwrap() = rows;
    }

    /// A coin migrated: start watching it for the BOOST and, when the lane is on and the mechanism is observed, for an entry.
    pub fn on_migration(&self, mint: &str, symbol: &str, now_ms: i64) {
        if !self.cfg.detect && !self.on() {
            return;
        }
        let mut w = self.watch.lock().unwrap();
        if w.len() >= MAX_WATCHED || w.contains_key(mint) {
            return;
        }
        w.insert(mint.to_string(), Watch { symbol: symbol.to_string(), migrated_ms: now_ms, last_detect_ms: 0, seen: Default::default(), fetched: 0, boosts: 0, tried_entry: false });
        self.db.with_conn(|c| {
            let _ = c.execute("INSERT OR IGNORE INTO boost_watch(mint,symbol,migrated_ms) VALUES(?,?,?)", params![mint, symbol, now_ms]);
        });
    }

    /// (coins watched for the whole window, coins on which a buy-and-burn was seen, total burn transactions).
    pub fn observed(&self) -> (u32, u32) {
        self.db.with_conn(|c| {
            let n = c.query_row("SELECT COUNT(*) FROM boost_watch", [], |r| r.get::<_, i64>(0)).unwrap_or(0);
            let b = c.query_row("SELECT COUNT(*) FROM boost_watch WHERE boosts>0", [], |r| r.get::<_, i64>(0)).unwrap_or(0);
            (n as u32, b as u32)
        })
    }

    /// The mechanism counts as observed once `minObservations` different coins showed a buy-and-burn.
    pub fn ready(&self) -> bool {
        self.observed().1 >= self.cfg.min_observations
    }

    fn fixed_and_pct(&self, spot: f64) -> (f64, f64) {
        let fm = FeeModel::from_fees(&self.fees);
        (fm.priority_sol + fm.base_tx_sol + fm.jito_sol, self.cfg.pool_fee_pct(spot) + fm.portal_pct)
    }

    /// One pass. `allow_new` is false while the kill switch or an update is on: no new entries, and open positions close.
    pub async fn tick(&self, now_ms: i64, allow_new: bool) {
        self.detect(now_ms).await;
        self.enter(now_ms, allow_new).await;
        self.manage(now_ms, !allow_new).await;
        // forget watches that are past both windows
        let keep_ms = (self.cfg.detect_secs.max(self.cfg.entry_within_secs) as i64 + 30) * 1000;
        self.watch.lock().unwrap().retain(|_, w| now_ms - w.migrated_ms <= keep_ms);
    }

    async fn detect(&self, now_ms: i64) {
        if !self.cfg.detect && !self.on() {
            return;
        }
        let due: Vec<(String, i64)> = {
            let mut w = self.watch.lock().unwrap();
            w.iter_mut()
                .filter(|(_, x)| now_ms - x.migrated_ms <= self.cfg.detect_secs as i64 * 1000 && now_ms - x.last_detect_ms >= DETECT_EVERY_MS && x.fetched < MAX_TX_PER_COIN)
                .map(|(m, x)| {
                    x.last_detect_ms = now_ms;
                    (m.clone(), x.migrated_ms)
                })
                .collect()
        };
        for (mint, migrated_ms) in due {
            let Ok(sigs) = self.chain.signatures(&mint, 40).await else { continue };
            let fresh: Vec<String> = {
                let w = self.watch.lock().unwrap();
                let Some(x) = w.get(&mint) else { continue };
                sigs.into_iter().filter(|s| !x.seen.contains(s)).take(MAX_TX_PER_COIN.saturating_sub(x.fetched)).collect()
            };
            for sig in fresh {
                {
                    let mut w = self.watch.lock().unwrap();
                    if let Some(x) = w.get_mut(&mint) {
                        x.seen.insert(sig.clone());
                        x.fetched += 1;
                    }
                }
                let Ok(tx) = self.chain.transaction(&sig).await else { continue };
                if let Some(b) = parse_boost(&tx, &mint, migrated_ms, self.cfg.detect_secs as i64 * 1000) {
                    if let Some(x) = self.watch.lock().unwrap().get_mut(&mint) {
                        x.boosts += 1;
                    }
                    self.db.with_conn(|c| {
                        let _ = c.execute("UPDATE boost_watch SET boosts=boosts+1, burned_raw=burned_raw+? WHERE mint=?", params![b.burned_raw, mint]);
                    });
                }
            }
        }
    }

    async fn enter(&self, now_ms: i64, allow_new: bool) {
        if !self.on() || !allow_new || !self.ready() {
            return;
        }
        let cands: Vec<(String, String)> = {
            let w = self.watch.lock().unwrap();
            w.iter().filter(|(_, x)| !x.tried_entry && now_ms - x.migrated_ms <= self.cfg.entry_within_secs as i64 * 1000).map(|(m, x)| (m.clone(), x.symbol.clone())).collect()
        };
        for (mint, symbol) in cands {
            if self.open.lock().unwrap().len() >= self.cfg.max_open as usize {
                return;
            }
            // the pool may not be listed in the first seconds: try again until the entry window closes
            let Ok(pool) = self.pools.pool(&mint).await else { continue };
            if let Some(x) = self.watch.lock().unwrap().get_mut(&mint) {
                x.tried_entry = true;
            }
            let Some((x, y)) = pool.reserves() else { continue };
            let (fixed, pct) = self.fixed_and_pct(pool.price);
            let Some((tokens, _avg, impact)) = amm_buy(x, y, self.cfg.size_sol, pct, fixed) else { continue };
            if impact > MAX_IMPACT_PCT {
                continue;
            }
            let id = self.db.with_conn(|c| {
                let _ = c.execute("INSERT INTO boost_paper(mint,symbol,entry_ms,size_sol,tokens,entry_spot,state) VALUES(?,?,?,?,?,?,'open')", params![mint, symbol, now_ms, self.cfg.size_sol, tokens, pool.price]);
                c.last_insert_rowid()
            });
            self.open.lock().unwrap().push(Open { id, mint, entry_ms: now_ms, size_sol: self.cfg.size_sol, tokens, entry_spot: pool.price });
        }
    }

    async fn manage(&self, now_ms: i64, force: bool) {
        let open: Vec<Open> = self.open.lock().unwrap().clone();
        for o in open {
            let due = {
                let mut lp = self.last_poll.lock().unwrap();
                let last = lp.get(&o.mint).copied().unwrap_or(0);
                if force || now_ms - last >= self.cfg.poll_secs as i64 * 1000 {
                    lp.insert(o.mint.clone(), now_ms);
                    true
                } else {
                    false
                }
            };
            if !due {
                continue;
            }
            let pool = self.pools.pool(&o.mint).await.ok();
            let spot = pool.as_ref().map(|p| p.price).unwrap_or(0.0);
            let reason = if force { Some("kill-switch") } else { exit_reason(o.entry_spot, spot, o.entry_ms, now_ms, &self.cfg) };
            // a pool we cannot read for a long time is closed at the last known value after twice the hold time
            let reason = reason.or(if pool.is_none() && now_ms - o.entry_ms >= self.cfg.exit_after_secs as i64 * 2000 { Some("no-price") } else { None });
            let Some(reason) = reason else { continue };
            let (fixed, pct) = self.fixed_and_pct(spot);
            let out = match pool.as_ref().and_then(|p| p.reserves()) {
                Some((x, y)) => amm_sell(x, y, o.tokens, pct, fixed),
                None => 0.0,
            };
            let pnl = out - o.size_sol;
            self.db.with_conn(|c| {
                let _ = c.execute("UPDATE boost_paper SET state='closed', exit_ms=?, exit_spot=?, pnl_sol=?, ret=?, reason=? WHERE id=?", params![now_ms, spot, pnl, if o.size_sol > 0.0 { pnl / o.size_sol } else { 0.0 }, reason, o.id]);
            });
            self.open.lock().unwrap().retain(|p| p.id != o.id);
        }
    }

    pub fn view(&self, min_trades: u32, resamples: u32) -> BoostView {
        let (watched, with_boost) = self.observed();
        let pts: Vec<Point> = self.db.with_conn(|c| {
            let Ok(mut st) = c.prepare("SELECT COALESCE(exit_ms,entry_ms), COALESCE(pnl_sol,0), COALESCE(ret,0) FROM boost_paper WHERE state='closed'") else { return vec![] };
            st.query_map([], |r| Ok(Point { ts: r.get(0)?, pnl_sol: r.get(1)?, ret: r.get(2)? })).map(|it| it.flatten().collect()).unwrap_or_default()
        });
        let status = if with_boost >= self.cfg.min_observations { "observed" } else { "not observed" };
        let note = if with_boost >= self.cfg.min_observations {
            format!("A buy-and-burn was seen right after the migration of {with_boost} of {watched} watched coins. The detector is a heuristic: we have not confirmed it against a real BOOST transaction.")
        } else if watched == 0 {
            "No coin has migrated since the app started watching, so BOOST has not been looked for yet. The lane stays out until the buy-and-burn has been seen on enough coins.".to_string()
        } else {
            format!("{with_boost} of {watched} watched coins showed a buy-and-burn after migrating (needs {} different coins). Until then the lane stays out even when it is switched on. If BOOST is gone, or the detector cannot recognise it, this stays at not observed.", self.cfg.min_observations)
        };
        BoostView { enabled: self.on(), detecting: self.cfg.detect || self.on(), status: status.into(), watched, coins_with_boost: with_boost, needs: self.cfg.min_observations, open: self.open.lock().unwrap().len() as u32, board: leaderboard::board(&pts, min_trades, resamples), note }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct BoostView {
    pub enabled: bool,
    pub detecting: bool,
    /// "observed" or "not observed".
    pub status: String,
    pub watched: u32,
    pub coins_with_boost: u32,
    pub needs: u32,
    pub open: u32,
    pub board: Board,
    pub note: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const MINT: &str = "MINT111";

    fn tx(sig: &str, at_s: i64, keys: &[&str], burn_mint: &str, amount: &str, err: bool) -> Value {
        json!({
            "blockTime": at_s,
            "meta": { "err": if err { json!({"InstructionError": [0, "Custom"]}) } else { Value::Null }, "innerInstructions": [ { "index": 0, "instructions": [ { "parsed": { "type": "burn", "info": { "mint": burn_mint, "amount": amount, "authority": "AUTH" } }, "program": "spl-token" } ] } ] },
            "transaction": { "signatures": [sig], "message": { "accountKeys": keys.iter().map(|k| json!({"pubkey": k})).collect::<Vec<_>>(), "instructions": [] } }
        })
    }

    #[test]
    fn the_pool_fee_follows_the_official_market_cap_table() {
        let c = PostGradBoost::default();
        // a coin graduates near 411 SOL of market cap
        assert_eq!(c.pool_fee_pct(411.0 / 1e9), 1.25);
        assert_eq!(c.pool_fee_pct(420.0 / 1e9), 1.20);
        assert_eq!(c.pool_fee_pct(1469.0 / 1e9), 1.20);
        assert_eq!(c.pool_fee_pct(1470.0 / 1e9), 1.15);
        assert_eq!(c.pool_fee_pct(200_000.0 / 1e9), 0.30);
        assert_eq!(c.pool_fee_pct(0.0), 1.25, "an unknown price pays the dearest tier");
        assert_eq!(PostGradBoost { pool_fee_pct_per_side: 2.0, ..c }.pool_fee_pct(411.0 / 1e9), 2.0);
    }

    #[test]
    fn a_buy_and_burn_inside_the_window_is_found() {
        let t = tx("S1", 1_000_100, &["A", PUMP_AMM_PROGRAM], MINT, "5000000", false);
        let b = parse_boost(&t, MINT, 1_000_000_000, 300_000).unwrap();
        assert_eq!((b.signature.as_str(), b.burned_raw, b.at_ms), ("S1", 5_000_000.0, 1_000_100_000));
        // the burn instruction may also be at the top level and a burnChecked
        let mut top = tx("S2", 1_000_100, &[PUMP_PROGRAM], MINT, "0", false);
        top["meta"]["innerInstructions"] = json!([]);
        top["transaction"]["message"]["instructions"] = json!([ { "parsed": { "type": "burnChecked", "info": { "mint": MINT, "tokenAmount": { "amount": "42" } } } } ]);
        assert_eq!(parse_boost(&top, MINT, 1_000_000_000, 300_000).unwrap().burned_raw, 42.0);
    }

    #[test]
    fn other_transactions_are_not_a_boost() {
        let ok = tx("S", 1_000_100, &[PUMP_AMM_PROGRAM], MINT, "10", false);
        assert!(parse_boost(&ok, MINT, 1_000_000_000, 300_000).is_some());
        // a failed transaction, a burn of another mint, outside the window, no pump program, a zero burn
        assert!(parse_boost(&tx("S", 1_000_100, &[PUMP_AMM_PROGRAM], MINT, "10", true), MINT, 1_000_000_000, 300_000).is_none());
        assert!(parse_boost(&tx("S", 1_000_100, &[PUMP_AMM_PROGRAM], "OTHER", "10", false), MINT, 1_000_000_000, 300_000).is_none());
        assert!(parse_boost(&tx("S", 1_000_400, &[PUMP_AMM_PROGRAM], MINT, "10", false), MINT, 1_000_000_000, 300_000).is_none());
        assert!(parse_boost(&tx("S", 999_000, &[PUMP_AMM_PROGRAM], MINT, "10", false), MINT, 1_000_000_000, 300_000).is_none());
        assert!(parse_boost(&tx("S", 1_000_100, &["SOMEONE", "ELSE"], MINT, "10", false), MINT, 1_000_000_000, 300_000).is_none());
        assert!(parse_boost(&tx("S", 1_000_100, &[PUMP_AMM_PROGRAM], MINT, "0", false), MINT, 1_000_000_000, 300_000).is_none());
        assert!(parse_boost(&json!({}), MINT, 0, 1).is_none());
    }

    #[test]
    fn the_dexscreener_pair_is_read_and_the_deepest_pumpswap_pool_wins() {
        let v = json!({"pairs": [
            {"dexId": "raydium", "pairAddress": "R", "priceNative": "0.5", "liquidity": {"quote": 900.0}, "quoteToken": {"symbol": "SOL"}},
            {"dexId": "pumpswap", "pairAddress": "P1", "priceNative": "0.00001", "liquidity": {"quote": 60.0}, "quoteToken": {"symbol": "SOL"}},
            {"dexId": "pumpswap", "pairAddress": "P2", "priceNative": "0.00002", "liquidity": {"quote": 80.0}, "quoteToken": {"symbol": "SOL"}},
            {"dexId": "pumpswap", "pairAddress": "P3", "priceNative": "0.1", "liquidity": {"quote": 500.0}, "quoteToken": {"symbol": "USDC"}}
        ]});
        let p = parse_dex(&v).unwrap();
        assert_eq!((p.pair.as_str(), p.price, p.quote_sol), ("P2", 0.00002, 80.0));
        assert!(parse_dex(&json!({"pairs": []})).is_none());
        assert!(parse_dex(&json!({"pairs": [{"dexId": "pumpswap", "priceNative": "x"}]})).is_none());
        let (x, y) = p.reserves().unwrap();
        assert!((x - 80.0).abs() < 1e-9 && (y - 4_000_000.0).abs() < 1e-6);
    }

    #[test]
    fn the_paper_fill_follows_constant_product_with_fees() {
        // 80 SOL and 4,000,000 tokens: a 0.1 SOL buy moves the price about 0.25%
        let (tok, avg, impact) = amm_buy(80.0, 4_000_000.0, 0.1, 0.5, 0.0006).unwrap();
        assert!(tok > 4_900.0 && tok < 5_000.0, "{tok}");
        assert!(avg > 0.00002 && avg < 0.0000205, "{avg}");
        assert!(impact > 0.2 && impact < 0.3, "{impact}");
        // selling it all back against the same reserves loses the round-trip fees and a little impact, no more
        let out = amm_sell(80.1, 4_000_000.0 - tok, tok, 0.5, 0.0006);
        assert!(out < 0.1 && out > 0.095, "{out}");
        // a size the pool cannot take cleanly has a big impact
        let (_, _, big) = amm_buy(2.0, 100_000.0, 0.1, 0.5, 0.0006).unwrap();
        assert!(big > MAX_IMPACT_PCT);
        assert!(amm_buy(0.0, 1.0, 0.1, 0.5, 0.0).is_none());
        assert_eq!(amm_sell(1.0, 1.0, 0.0, 0.5, 0.0), 0.0);
    }

    #[test]
    fn exit_at_five_minutes_or_the_stop() {
        let c = PostGradBoost::default();
        assert_eq!(exit_reason(1.0, 0.84, 0, 10_000, &c), Some("stop"));
        assert_eq!(exit_reason(1.0, 0.86, 0, 10_000, &c), None);
        assert_eq!(exit_reason(1.0, 1.4, 0, 300_000, &c), Some("time"));
        assert_eq!(exit_reason(1.0, 1.4, 0, 299_999, &c), None);
        assert_eq!((c.exit_after_secs, c.stop_pct, c.entry_within_secs), (300, 15.0, 30));
    }

    // ---- the lane with fake chain and pool

    struct FakeChain {
        txs: Mutex<HashMap<String, Value>>,
        sigs: Vec<String>,
    }

    #[async_trait]
    impl Chain for FakeChain {
        async fn signatures(&self, _a: &str, _l: u32) -> Result<Vec<String>, String> {
            Ok(self.sigs.clone())
        }
        async fn transaction(&self, sig: &str) -> Result<Value, String> {
            self.txs.lock().unwrap().get(sig).cloned().ok_or_else(|| "none".into())
        }
    }

    struct FakePools {
        price: Mutex<f64>,
        listed: Mutex<bool>,
    }

    #[async_trait]
    impl Pools for FakePools {
        async fn pool(&self, _m: &str) -> Result<PoolState, String> {
            if !*self.listed.lock().unwrap() {
                return Err("not listed".into());
            }
            Ok(PoolState { pair: "P".into(), price: *self.price.lock().unwrap(), quote_sol: 80.0 })
        }
    }

    fn lane(enabled: bool, boost_on_chain: bool, min_obs: u32) -> (Arc<BoostLane>, Arc<FakePools>, Arc<Db>) {
        let db = Arc::new(Db::open(":memory:").unwrap());
        let mut txs = HashMap::new();
        let mut sigs = vec![];
        if boost_on_chain {
            // migration at t = 1_000_000 s; the burn is 10 s later
            txs.insert("B1".to_string(), tx("B1", 1_000_010, &[PUMP_AMM_PROGRAM], MINT, "123", false));
            sigs.push("B1".to_string());
        }
        let chain = Arc::new(FakeChain { txs: Mutex::new(txs), sigs });
        let pools = Arc::new(FakePools { price: Mutex::new(0.00002), listed: Mutex::new(true) });
        let cfg = PostGradBoost { enabled, min_observations: min_obs, ..PostGradBoost::default() };
        let fees = crate::config::Config::from_json(include_str!("../../config.json")).unwrap().fees;
        (BoostLane::new(cfg, fees, db.clone(), chain, pools.clone()), pools, db)
    }

    const T0: i64 = 1_000_000_000;

    #[tokio::test]
    async fn the_lane_is_off_by_default_and_says_not_observed() {
        assert!(!PostGradBoost::default().enabled);
        let (l, _p, _db) = lane(false, false, 3);
        l.on_migration(MINT, "COIN", T0);
        l.tick(T0 + 5_000, true).await;
        let v = l.view(30, 200);
        assert_eq!((v.status.as_str(), v.enabled, v.open, v.board.trades), ("not observed", false, 0, 0));
        assert!(v.note.contains("stays out"));
    }

    #[tokio::test]
    async fn detection_counts_coins_and_the_lane_waits_for_enough_of_them() {
        let (l, _p, _db) = lane(true, true, 2);
        l.on_migration(MINT, "COIN", T0);
        l.tick(T0 + 20_000, true).await;
        // one coin showed a boost, two are needed: no entry yet even though the lane is on
        assert_eq!(l.observed(), (1, 1));
        assert!(!l.ready());
        assert_eq!(l.view(30, 200).open, 0);
        assert_eq!(l.view(30, 200).status, "not observed");
    }

    #[tokio::test]
    async fn once_observed_it_buys_within_30_seconds_and_sells_at_five_minutes() {
        let (l, pools, db) = lane(true, true, 1);
        l.on_migration(MINT, "COIN", T0);
        l.tick(T0 + 20_000, true).await;
        assert!(l.ready());
        let v = l.view(30, 200);
        assert_eq!((v.status.as_str(), v.open), ("observed", 1));
        // price rises 10%, nothing happens until the time is up
        *pools.price.lock().unwrap() = 0.000022;
        l.tick(T0 + 120_000, true).await;
        assert_eq!(l.view(30, 200).open, 1);
        l.tick(T0 + 20_000 + 300_000, true).await;
        let v = l.view(30, 200);
        assert_eq!((v.open, v.board.trades), (0, 1));
        let (reason, pnl): (String, f64) = db.with_conn(|c| c.query_row("SELECT reason, pnl_sol FROM boost_paper", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap());
        assert_eq!(reason, "time");
        assert!(pnl > 0.0 && pnl < 0.02, "a 10% gain less fees: {pnl}");
    }

    #[tokio::test]
    async fn a_15_percent_drop_stops_it_out_and_a_late_listing_is_not_bought() {
        let (l, pools, db) = lane(true, true, 1);
        l.on_migration(MINT, "COIN", T0);
        l.tick(T0 + 20_000, true).await;
        *pools.price.lock().unwrap() = 0.00001;
        l.tick(T0 + 40_000, true).await;
        let (reason, pnl): (String, f64) = db.with_conn(|c| c.query_row("SELECT reason, pnl_sol FROM boost_paper", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap());
        assert_eq!(reason, "stop");
        assert!(pnl < -0.04);
        // a pool that is only listed after the 30 s window is not bought
        let (l2, p2, _) = lane(true, true, 1);
        *p2.listed.lock().unwrap() = false;
        l2.on_migration(MINT, "COIN", T0);
        l2.tick(T0 + 20_000, true).await;
        *p2.listed.lock().unwrap() = true;
        l2.tick(T0 + 45_000, true).await;
        assert_eq!(l2.view(30, 200).open, 0);
    }

    #[tokio::test]
    async fn the_kill_switch_stops_new_entries_and_closes_open_positions_and_a_restart_keeps_them() {
        let (l, _p, db) = lane(true, true, 1);
        l.on_migration(MINT, "COIN", T0);
        l.tick(T0 + 20_000, true).await;
        assert_eq!(l.view(30, 200).open, 1);
        // a restart: a new lane object on the same database finds the open position
        let chain = Arc::new(FakeChain { txs: Mutex::new(HashMap::new()), sigs: vec![] });
        let pools = Arc::new(FakePools { price: Mutex::new(0.00002), listed: Mutex::new(true) });
        let fees = crate::config::Config::from_json(include_str!("../../config.json")).unwrap().fees;
        let l2 = BoostLane::new(PostGradBoost { enabled: true, min_observations: 1, ..PostGradBoost::default() }, fees, db.clone(), chain, pools);
        assert_eq!(l2.view(30, 200).open, 1);
        l2.tick(T0 + 30_000, false).await;
        let v = l2.view(30, 200);
        assert_eq!((v.open, v.board.trades), (0, 1));
        let reason: String = db.with_conn(|c| c.query_row("SELECT reason FROM boost_paper", [], |r| r.get(0)).unwrap());
        assert_eq!(reason, "kill-switch");
    }

    #[tokio::test]
    async fn detection_runs_with_the_lane_off_and_never_enters() {
        let (l, _p, _db) = lane(false, true, 1);
        l.on_migration(MINT, "COIN", T0);
        l.tick(T0 + 20_000, true).await;
        assert_eq!(l.observed(), (1, 1));
        let v = l.view(30, 200);
        assert!(v.detecting && !v.enabled);
        assert_eq!(v.open, 0);
        // detection off as well: nothing is watched
        let db = Arc::new(Db::open(":memory:").unwrap());
        let fees = crate::config::Config::from_json(include_str!("../../config.json")).unwrap().fees;
        let off = BoostLane::new(PostGradBoost { enabled: false, detect: false, ..PostGradBoost::default() }, fees, db, Arc::new(FakeChain { txs: Mutex::new(HashMap::new()), sigs: vec![] }), Arc::new(FakePools { price: Mutex::new(1.0), listed: Mutex::new(true) }));
        off.on_migration(MINT, "COIN", T0);
        assert_eq!(off.observed(), (0, 0));
    }
}
