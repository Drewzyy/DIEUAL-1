//! Solana RPC access (HTTP JSON-RPC with a rate limiter) and the free trade feed.
//!
//! PumpPortal's `subscribeTokenTrade` needs an API key funded with 0.02 SOL (verified live 2026-11-26), so it is
//! NOT used. Instead one RPC WebSocket carries `logsSubscribe {mentions:[bondingCurve]}` per observed token and
//! the pump.fun TradeEvent in the logs is decoded (buy/sell, wallet, SOL, reserves, slot). Free, real time.
//! The endpoint is configurable (public mainnet-beta here, Helius later). Keys are masked in every log line.

use crate::net::{connect_wss, http_client, mask};
use crate::pump::{trades_from_logs_notification, Trade};
use crate::shield::rules::{parse_mint_account, Holder, MintInfo};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::time::Instant;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;

pub const PUBLIC_RPC: &str = "https://api.mainnet-beta.solana.com";

/// An answer that says "the node could not be asked right now" (queue full, rate limit, network, timeout), as opposed to an answer about
/// the coin. A check that failed this way is undecided, not unsafe: it is tried again later and never counts as a verdict on the coin.
pub fn is_transient_node_error(e: &str) -> bool {
    let e = e.to_ascii_lowercase();
    ["rpc busy", "429", "rate limited", "rpc send", "rpc body", "timed out", "timeout", "not visible after", "no token accounts visible yet"].iter().any(|k| e.contains(k))
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// Longest a normal (entry side) call may wait for its turn before it is refused instead. Under a 429 or a launch flood this
/// keeps the queue from growing without bound.
pub const MAX_QUEUE_WAIT: Duration = Duration::from_secs(3);

/// Longest an exit read waits for its turn before it is skipped.
pub const MAX_PRIORITY_WAIT: Duration = Duration::from_secs(4);

/// The share of the rate limit that exit reads may use.
pub const PRIORITY_SHARE: f64 = 0.7;

/// Simple async rate limiter: at most `per_sec` acquisitions per second. Exit checks use `acquire_priority` and never wait
/// behind queued entry lookups; every priority grant also pushes the normal queue back one slot so the average rate holds.
pub struct Limiter {
    interval: Duration,
    /// (next free slot for normal callers, next free slot for priority callers)
    next: tokio::sync::Mutex<(Instant, Instant)>,
}

impl Limiter {
    pub fn new(per_sec: f64) -> Self {
        let now = Instant::now();
        Limiter { interval: Duration::from_secs_f64(1.0 / per_sec), next: tokio::sync::Mutex::new((now, now)) }
    }
    /// Wait for a slot, however long it takes.
    pub async fn acquire(&self) {
        let _ = self.take(None).await;
    }
    /// Wait for a slot unless it is more than `max_wait` away; false means the caller was shed and must not call the node.
    pub async fn try_acquire(&self, max_wait: Duration) -> bool {
        self.take(Some(max_wait)).await
    }
    /// A slot for an exit check: only waits behind other priority calls. Waits as long as it takes.
    pub async fn acquire_priority(&self) {
        let _ = self.take_priority(None).await;
    }
    /// A slot for an exit check unless it is more than `max_wait` away (the read is then skipped; the position keeps its last price
    /// and the next trade event or read refreshes it). Without this cap a burst of exit reads queues up for ever, because the reads
    /// that gave up still keep their slots.
    pub async fn try_acquire_priority(&self, max_wait: Duration) -> bool {
        self.take_priority(Some(max_wait)).await
    }
    async fn take_priority(&self, max_wait: Option<Duration>) -> bool {
        let wait = {
            let mut n = self.next.lock().await;
            let now = Instant::now();
            let at = n.1.max(now);
            let wait = at.saturating_duration_since(now);
            if max_wait.is_some_and(|m| wait > m) {
                return false;
            }
            // exit reads run at 70% of the limit at most, and each grant pushes the normal queue back by that share only: a steady
            // stream of exit reads can slow the entry lookups down to about 40% of the limit, never to nothing
            n.1 = at + self.interval.mul_f64(1.0 / PRIORITY_SHARE);
            n.0 = n.0.max(now) + self.interval.mul_f64(PRIORITY_SHARE);
            wait
        };
        if !wait.is_zero() {
            tokio::time::sleep(wait).await;
        }
        true
    }
    /// Reserve the next normal slot and say how long to wait for it; None when that is longer than `max_wait`.
    async fn reserve(&self, max_wait: Option<Duration>) -> Option<Duration> {
        let mut n = self.next.lock().await;
        let now = Instant::now();
        let at = n.0.max(now);
        let wait = at.saturating_duration_since(now);
        if max_wait.is_some_and(|m| wait > m) {
            return None;
        }
        n.0 = at + self.interval;
        Some(wait)
    }
    async fn take(&self, max_wait: Option<Duration>) -> bool {
        match self.reserve(max_wait).await {
            None => false,
            Some(wait) => {
                if !wait.is_zero() {
                    tokio::time::sleep(wait).await;
                }
                true
            }
        }
    }
}

pub struct Rpc {
    url: std::sync::RwLock<String>,
    http: reqwest::Client,
    limiter: Limiter,
    /// Estimated Helius credits used today (calls here, stream data in the feed task).
    pub meter: Arc<crate::credits::CreditMeter>,
    /// What the node did with our calls since the app started (and when each kind of refusal last happened), for "Why no trades?".
    pub outcomes: Arc<CallOutcomes>,
}

#[derive(Default)]
pub struct CallOutcomes {
    pub ok: std::sync::atomic::AtomicU64,
    /// Calls not made because our own queue was full (entry side or exit side).
    pub shed: std::sync::atomic::AtomicU64,
    /// Calls the node answered with HTTP 429 (rate limit or credits used up).
    pub limited: std::sync::atomic::AtomicU64,
    /// Network failures and errors the node reported.
    pub failed: std::sync::atomic::AtomicU64,
    pub last_shed_ms: std::sync::atomic::AtomicI64,
    pub last_limited_ms: std::sync::atomic::AtomicI64,
}

impl Rpc {
    pub fn new(url: &str, per_sec: f64) -> Self {
        Rpc { url: std::sync::RwLock::new(url.to_string()), http: http_client(), limiter: Limiter::new(per_sec), meter: Arc::new(crate::credits::CreditMeter::default()), outcomes: Default::default() }
    }
    pub(crate) fn url(&self) -> String {
        self.url.read().unwrap().clone()
    }
    /// Hot swap: later calls go to the new endpoint (a saved Helius key takes effect without a restart).
    pub fn set_url(&self, url: &str) {
        *self.url.write().unwrap() = url.to_string();
    }
    /// URL with keys hidden. Always use this in logs.
    pub fn masked_url(&self) -> String {
        mask(&self.url())
    }
    pub fn ws_url(&self) -> String {
        self.url().replacen("https://", "wss://", 1).replacen("http://", "ws://", 1)
    }

    pub async fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        if !self.limiter.try_acquire(MAX_QUEUE_WAIT).await {
            self.outcomes.shed.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            self.outcomes.last_shed_ms.store(now_ms(), std::sync::atomic::Ordering::Relaxed);
            return Err("rpc busy (queue full)".into());
        }
        self.send(method, params).await
    }

    /// Same as `call` for exit management: never queued behind entry lookups and never shed.
    pub async fn call_priority(&self, method: &str, params: Value) -> Result<Value, String> {
        if !self.limiter.try_acquire_priority(MAX_PRIORITY_WAIT).await {
            self.outcomes.shed.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            self.outcomes.last_shed_ms.store(now_ms(), std::sync::atomic::Ordering::Relaxed);
            return Err("rpc busy (exit queue full)".into());
        }
        self.send(method, params).await
    }

    async fn send(&self, method: &str, params: Value) -> Result<Value, String> {
        use std::sync::atomic::Ordering::Relaxed;
        let body = json!({"jsonrpc":"2.0","id":1,"method":method,"params":params});
        let resp = match self.http.post(self.url()).timeout(Duration::from_secs(8)).json(&body).send().await {
            Ok(r) => r,
            Err(e) => {
                self.outcomes.failed.fetch_add(1, Relaxed);
                return Err(mask(&format!("rpc send: {e}")));
            }
        };
        let status = resp.status();
        if status.as_u16() == 429 {
            self.outcomes.limited.fetch_add(1, Relaxed);
            self.outcomes.last_limited_ms.store(now_ms(), Relaxed);
            return Err("rpc rate limited (429)".into());
        }
        self.meter.add_call(method, now_ms());
        let v: Value = match resp.json().await {
            Ok(v) => v,
            Err(e) => {
                self.outcomes.failed.fetch_add(1, Relaxed);
                return Err(mask(&format!("rpc body: {e}")));
            }
        };
        if let Some(err) = v.get("error") {
            self.outcomes.failed.fetch_add(1, Relaxed);
            return Err(format!("rpc error: {}", err["message"].as_str().unwrap_or("unknown")));
        }
        self.outcomes.ok.fetch_add(1, Relaxed);
        Ok(v["result"].clone())
    }

    /// Mint account parsed on-chain. New mints are not visible at `confirmed` yet, so poll at `processed`
    /// (8 x 750 ms, SPEC 7). Each attempt is one RPC call.
    pub async fn get_mint(&self, mint: &str) -> Result<MintInfo, String> {
        for attempt in 0..8 {
            // a full queue is not "the mint does not exist": wait and ask again within the same 8 tries (a 429 is not retried here: hammering a limited key makes it worse)
            let r = match self.call("getAccountInfo", json!([mint, {"encoding":"jsonParsed","commitment":"processed"}])).await {
                Ok(r) => r,
                Err(e) if e.contains("rpc busy") && attempt < 7 => {
                    tokio::time::sleep(Duration::from_millis(750)).await;
                    continue;
                }
                Err(e) => return Err(e),
            };
            if !r["value"].is_null() {
                return parse_mint_account(&r["value"]);
            }
            if attempt < 7 {
                tokio::time::sleep(Duration::from_millis(750)).await;
            }
        }
        Err("mint account not visible after 8 polls".into())
    }

    /// Bonding-curve account state (RPC fallback for the exit loop). Layout: 8-byte discriminator, then
    /// virtualTokenReserves, virtualSolReserves, realTokenReserves, realSolReserves, tokenTotalSupply (u64 LE), complete (u8).
    pub async fn curve_state(&self, curve_addr: &str) -> Result<(crate::curve::Curve, bool), String> {
        let r = self.call_priority("getAccountInfo", json!([curve_addr, {"encoding":"base64","commitment":"processed"}])).await?;
        let b64 = r["value"]["data"][0].as_str().ok_or("curve account not found")?;
        use base64::Engine;
        let d = base64::engine::general_purpose::STANDARD.decode(b64).map_err(|e| e.to_string())?;
        decode_curve_account(&d)
    }

    /// The full bonding-curve account (mayhem flag, quote mint, holder rewards, creation slot).
    pub async fn curve_account(&self, curve_addr: &str) -> Result<CurveAccount, String> {
        let d = self.account_bytes(curve_addr).await?;
        decode_curve_account_full(&d)
    }

    /// The pump `Global` fee fields (read live: the block 0 tax rate can change).
    pub async fn global_fees(&self) -> Result<GlobalFees, String> {
        let d = self.account_bytes(GLOBAL_ACCOUNT).await?;
        decode_global_fees(&d)
    }

    async fn account_bytes(&self, addr: &str) -> Result<Vec<u8>, String> {
        let r = self.call("getAccountInfo", json!([addr, {"encoding":"base64","commitment":"processed"}])).await?;
        let b64 = r["value"]["data"][0].as_str().ok_or("account not found")?;
        use base64::Engine;
        base64::engine::general_purpose::STANDARD.decode(b64).map_err(|e| e.to_string())
    }

    /// Biggest holders from the chain itself (no RugCheck): `getTokenLargestAccounts` gives token accounts, then
    /// `getMultipleAccounts` gives each account's owner wallet. `supply_raw` is the mint's supply in base units.
    pub async fn top_holders(&self, mint: &str, supply_raw: f64) -> Result<Vec<Holder>, String> {
        let largest = self.call("getTokenLargestAccounts", json!([mint, {"commitment":"processed"}])).await?;
        let addrs: Vec<String> = largest["value"].as_array().map(|a| a.iter().filter_map(|e| e["address"].as_str().map(String::from)).collect()).unwrap_or_default();
        if addrs.is_empty() {
            return Err("no token accounts visible yet".into());
        }
        let multi = self.call("getMultipleAccounts", json!([addrs, {"encoding":"jsonParsed","commitment":"processed"}])).await?;
        parse_top_holders(&largest, &multi, supply_raw)
    }

    /// The pump.fun trades inside one confirmed transaction (top-of-stack rule applies, SPEC 5).
    pub async fn transaction_trades(&self, sig: &str) -> Result<Vec<Trade>, String> {
        let r = self.call("getTransaction", json!([sig, {"encoding":"json","commitment":"confirmed","maxSupportedTransactionVersion":0}])).await?;
        trades_from_transaction(&r, now_ms())
    }

    /// Trades of one coin that the live feed may have missed: recent signatures on the curve that are not stored yet, at most
    /// `cap` transactions read (each is one RPC call, so a reconnect can never burn the rate budget).
    pub async fn backfill_curve(&self, curve: &str, mint: &str, known: &HashSet<String>, cap: usize) -> Vec<Trade> {
        let Ok(sigs) = self.signatures(curve, 60).await else { return vec![] };
        let mut out = vec![];
        for sig in plan_backfill(&sigs, known, cap) {
            if let Ok(ts) = self.transaction_trades(&sig).await {
                out.extend(ts.into_iter().filter(|t| t.mint == mint));
            }
        }
        out
    }

    /// First funding of a wallet (SPEC 7c): the sender of its first incoming SOL transfer. Returns (status, funder, when ms,
    /// lamports) where status is `ok`, `none` (nothing found) or `old` (the wallet has 25 or more transactions or its first one
    /// is older than `fresh_hours`: not a new wallet, not judged). Two RPC calls at most.
    pub async fn first_funding(&self, wallet: &str, fresh_hours: u32) -> Result<(String, String, i64, u64), String> {
        let list = self.call("getSignaturesForAddress", json!([wallet, {"limit": crate::funder::FRESH_MAX_SIGNATURES, "commitment":"confirmed"}])).await?;
        let a = list.as_array().cloned().unwrap_or_default();
        if a.len() >= crate::funder::FRESH_MAX_SIGNATURES {
            return Ok(("old".into(), String::new(), 0, 0));
        }
        let Some(first) = a.last() else { return Ok(("none".into(), String::new(), 0, 0)) };
        let ms = first["blockTime"].as_i64().map(|t| t * 1000).unwrap_or(0);
        if ms > 0 && now_ms() - ms > fresh_hours as i64 * 3_600_000 {
            return Ok(("old".into(), String::new(), ms, 0));
        }
        let sig = first["signature"].as_str().ok_or("no signature")?;
        let tx = self.call("getTransaction", json!([sig, {"encoding":"jsonParsed","commitment":"confirmed","maxSupportedTransactionVersion":0}])).await?;
        Ok(match crate::funder::funding_source_from_tx(&tx, wallet) {
            Some((f, l)) => ("ok".into(), f, ms, l),
            None => ("none".into(), String::new(), ms, 0),
        })
    }

    /// SOL balance of a wallet in lamports (one `getBalance` call).
    pub async fn balance_lamports(&self, owner: &str) -> Result<u64, String> {
        let r = self.call("getBalance", json!([owner, {"commitment":"confirmed"}])).await?;
        r["value"].as_u64().ok_or_else(|| "no balance in the answer".to_string())
    }

    /// (signature, slot, failed) newest first.
    pub async fn signatures(&self, addr: &str, limit: u32) -> Result<Vec<(String, u64, bool)>, String> {
        let r = self.call("getSignaturesForAddress", json!([addr, {"limit": limit, "commitment":"confirmed"}])).await?;
        Ok(r.as_array()
            .map(|a| {
                a.iter()
                    .map(|e| (e["signature"].as_str().unwrap_or("").to_string(), e["slot"].as_u64().unwrap_or(0), !e["err"].is_null()))
                    .collect()
            })
            .unwrap_or_default())
    }
}

/// Pure part of `Rpc::top_holders`: owners and percentages from the two RPC answers.
pub fn parse_top_holders(largest: &Value, multi: &Value, supply_raw: f64) -> Result<Vec<Holder>, String> {
    if supply_raw <= 0.0 {
        return Err("mint supply unknown".into());
    }
    let list = largest["value"].as_array().ok_or("no holder list")?;
    let accts = multi["value"].as_array().ok_or("no account list")?;
    let mut out = vec![];
    for (i, e) in list.iter().enumerate() {
        let amount = e["amount"].as_str().and_then(|a| a.parse::<f64>().ok()).unwrap_or(0.0);
        let owner = accts.get(i).map(|a| &a["data"]["parsed"]["info"]["owner"]).and_then(|o| o.as_str()).unwrap_or("");
        if owner.is_empty() {
            // an account we cannot read must not be silently dropped: list it under its own address
            out.push(Holder { owner: e["address"].as_str().unwrap_or("").to_string(), pct: amount / supply_raw * 100.0, insider: false });
        } else {
            out.push(Holder { owner: owner.to_string(), pct: amount / supply_raw * 100.0, insider: false });
        }
    }
    Ok(out)
}

/// Smallest bonding-curve account we accept: everything up to and including `is_holder_reward` (byte 124). Accounts
/// written before a field existed are shorter and the missing trailing fields read as zero / false (pump-public-docs,
/// PUMP_PROGRAM_README "Fields appended to BondingCurve": 125, 151, 166 and 206 byte accounts exist; today's is 206).
pub const MIN_CURVE_ACCOUNT_LEN: usize = 125;

/// The bonding-curve account, decoded (pump IDL, BondingCurve): reserves at 8..48, `complete` at 48, `creator` 49..81,
/// `is_mayhem_mode` 81, `is_cashback_coin` 82, `quote_mint` 83..115, `is_holder_reward` 124, `created_at_slot` 166..174.
#[derive(Debug, Clone, PartialEq)]
pub struct CurveAccount {
    pub curve: crate::curve::Curve,
    pub complete: bool,
    pub creator: String,
    pub is_mayhem: bool,
    pub non_sol_quote: bool,
    pub is_holder_reward: bool,
    /// 0 on curves created before the field existed.
    pub created_at_slot: u64,
    pub len: usize,
}

pub fn decode_curve_account_full(d: &[u8]) -> Result<CurveAccount, String> {
    if d.len() < MIN_CURVE_ACCOUNT_LEN {
        return Err(format!("curve account too short ({} bytes, need at least {MIN_CURVE_ACCOUNT_LEN})", d.len()));
    }
    let u = |o: usize| d.get(o..o + 8).map(|b| u64::from_le_bytes(b.try_into().unwrap())).unwrap_or(0);
    let curve = crate::curve::Curve { v_tokens: u(8) as f64 / 1e6, v_sol: u(16) as f64 / 1e9, real_sol: u(32) as f64 / 1e9 };
    let quote = &d[83..115];
    let non_sol_quote = quote.iter().any(|b| *b != 0) && bs58::encode(quote).into_string() != crate::pump::WSOL_MINT;
    Ok(CurveAccount {
        curve,
        complete: d[48] != 0,
        creator: bs58::encode(&d[49..81]).into_string(),
        is_mayhem: d[81] != 0,
        non_sol_quote,
        is_holder_reward: d[124] != 0,
        created_at_slot: u(166),
        len: d.len(),
    })
}

/// Which signatures to fetch for a backfill: newest first, failed ones and ones we already hold skipped, at most `cap`.
pub fn plan_backfill(sigs: &[(String, u64, bool)], known: &HashSet<String>, cap: usize) -> Vec<String> {
    sigs.iter().filter(|(s, _, failed)| !*failed && !known.contains(s)).take(cap).map(|(s, _, _)| s.clone()).collect()
}

/// Trades from a `getTransaction` answer. A failed transaction has none. Time is the block time when the node gives one.
pub fn trades_from_transaction(r: &Value, fallback_ms: i64) -> Result<Vec<Trade>, String> {
    if r.is_null() {
        return Err("transaction not found".into());
    }
    if !r["meta"]["err"].is_null() {
        return Ok(vec![]);
    }
    let slot = r["slot"].as_u64().unwrap_or(0);
    let sig = r["transaction"]["signatures"][0].as_str().unwrap_or("");
    let ms = r["blockTime"].as_i64().map(|t| t * 1000).unwrap_or(fallback_ms);
    let logs: Vec<&str> = r["meta"]["logMessages"].as_array().map(|a| a.iter().filter_map(|l| l.as_str()).collect()).unwrap_or_default();
    Ok(crate::pump::trades_from_log_lines(logs.iter(), slot, sig, ms))
}

/// Liveness of the node connection. Any notification proves the node is still pushing. `slotSubscribe` (about 2.5 updates a
/// second, metered stream data) is only needed while nothing else arrives: it is asked for on connect and after
/// `SLOT_ASK_AFTER_MS` of quiet, and dropped again after `SLOT_DROP_AFTER_MS` of steady trade data. A half-open socket never fires
/// `close`; no notification of any kind for `SLOT_STALL_MS` means the socket is dead and is reopened, as before.
#[derive(Debug, Clone, Default)]
pub struct SlotWatch {
    start_ms: i64,
    /// Last notification of any kind.
    last_ms: Option<i64>,
    /// Last trade-log notification, and since when they have kept coming without a gap.
    real_ms: i64,
    flowing_since_ms: i64,
    /// We have asked for slot updates and not dropped them since.
    asked: bool,
    sub_id: Option<u64>,
    disabled: bool,
    pub slots_seen: u64,
}

pub const SLOT_SUB_ID: u64 = 1;
/// No notification for this long on a connection that has been delivering them = stalled.
pub const SLOT_STALL_MS: i64 = 6_000;
/// A connection that never delivers a first notification within this time is judged stalled too (unless the node refused the
/// slot subscription, which switches the watchdog off).
pub const SLOT_FIRST_WAIT_MS: i64 = 15_000;
/// Quiet for this long: ask for slot updates again (well inside `SLOT_STALL_MS`).
pub const SLOT_ASK_AFTER_MS: i64 = 2_500;
/// Trade data for this long without a quiet spell: the slot updates are not needed.
pub const SLOT_DROP_AFTER_MS: i64 = 30_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlotAction {
    Subscribe,
    Unsubscribe(u64),
}

impl SlotWatch {
    /// A new connection. The caller sends the first `slotSubscribe` itself.
    pub fn started(now_ms: i64) -> SlotWatch {
        SlotWatch { start_ms: now_ms, real_ms: now_ms, flowing_since_ms: now_ms, asked: true, ..Default::default() }
    }
    pub fn on_slot(&mut self, now_ms: i64) {
        self.last_ms = Some(now_ms);
        self.slots_seen += 1;
    }
    /// A trade-log notification arrived.
    pub fn on_data(&mut self, now_ms: i64) {
        if now_ms - self.real_ms >= SLOT_ASK_AFTER_MS {
            self.flowing_since_ms = now_ms;
        }
        self.real_ms = now_ms;
        self.last_ms = Some(now_ms);
    }
    /// The node answered `slotSubscribe` with this id.
    pub fn on_subscribed(&mut self, id: u64) {
        self.sub_id = Some(id);
    }
    /// The node refused `slotSubscribe`: no watchdog (the ping and the trade-silence health stay).
    pub fn disable(&mut self) {
        self.disabled = true;
    }
    /// Whether to start or stop the slot updates now. The caller sends the message.
    pub fn action(&mut self, now_ms: i64) -> Option<SlotAction> {
        if self.disabled {
            return None;
        }
        let quiet = now_ms - self.real_ms >= SLOT_ASK_AFTER_MS;
        if quiet && !self.asked {
            self.asked = true;
            return Some(SlotAction::Subscribe);
        }
        if !quiet && self.asked && now_ms - self.flowing_since_ms >= SLOT_DROP_AFTER_MS {
            let id = self.sub_id.take()?;
            self.asked = false;
            return Some(SlotAction::Unsubscribe(id));
        }
        None
    }
    /// Some(reason) when the connection should be dropped and reopened.
    pub fn check(&self, now_ms: i64) -> Option<String> {
        if self.disabled {
            return None;
        }
        match self.last_ms {
            Some(t) if now_ms - t > SLOT_STALL_MS => Some(format!("no update from the node for {} s (socket stalled)", (now_ms - t) / 1000)),
            None if now_ms - self.start_ms > SLOT_FIRST_WAIT_MS => Some(format!("no update from the node {} s after connecting (socket stalled)", (now_ms - self.start_ms) / 1000)),
            _ => None,
        }
    }
}

pub fn decode_curve_account(d: &[u8]) -> Result<(crate::curve::Curve, bool), String> {
    decode_curve_account_full(d).map(|a| (a.curve, a.complete))
}

/// The pump `Global` account (PDA of `["global"]`).
pub const GLOBAL_ACCOUNT: &str = "4wTV1YmiEkRvAtNtsSGPtUrqRYQMe5SKy2uB4Jjaxnjf";

/// Fee fields of `Global` (pump IDL): `fee_basis_points` 105, `creator_fee_basis_points` 154, `buyback_basis_points` 997,
/// `block0_tax_bps` 1096..1104 (docs/BLOCK0_TAX.md: live since 2026-11-27, 0 until further notice). A shorter account
/// (before a field existed) reads the missing ones as 0.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct GlobalFees {
    pub fee_bps: u64,
    pub creator_fee_bps: u64,
    pub buyback_bps: u64,
    pub block0_tax_bps: u64,
    pub len: usize,
}

pub fn decode_global_fees(d: &[u8]) -> Result<GlobalFees, String> {
    if d.len() < 113 {
        return Err(format!("global account too short ({} bytes)", d.len()));
    }
    let u = |o: usize| d.get(o..o + 8).map(|b| u64::from_le_bytes(b.try_into().unwrap())).unwrap_or(0);
    Ok(GlobalFees { fee_bps: u(105), creator_fee_bps: u(154), buyback_bps: u(997), block0_tax_bps: u(1096), len: d.len() })
}

impl GlobalFees {
    /// Per-side percent the curve charges: protocol plus creator fee.
    pub fn pump_pct_per_side(&self) -> f64 {
        (self.fee_bps + self.creator_fee_bps) as f64 / 100.0
    }
    pub fn block0_pct(&self) -> f64 {
        self.block0_tax_bps as f64 / 100.0
    }
}

// ------------------------------------------------------------------ trade store + log feed

/// One coin's trades, their dedup keys and its lifecycle state.
#[derive(Default)]
struct Book {
    trades: Vec<Trade>,
    /// Hashes of the dedup keys (8 bytes each: the keys were 100+ character strings).
    seen: HashSet<u64>,
    life: crate::lifecycle::CoinLife,
    /// Something wants this coin kept (a watch, an open position): never evicted while held.
    held: bool,
}

fn dedup_key(t: &Trade) -> u64 {
    crate::lifecycle::hash_str(&format!("{}:{}:{}", t.signature, t.user, t.is_buy))
}

/// A coin's lifecycle numbers (cheap to copy).
#[derive(Debug, Clone, Default)]
pub struct LifeLight {
    pub trades: u64,
    pub buys: u64,
    pub sells: u64,
    pub first_ms: i64,
    pub last_ms: i64,
    pub last_price: f64,
    pub peak_price: f64,
    /// Price of the first stored trade (close to the launch price).
    pub first_price: f64,
    pub real_sol: f64,
    pub graduated: bool,
    pub version: u64,
    pub unique_buyers: usize,
    pub flow60: f64,
    pub flow300: f64,
}

#[derive(Default)]
pub struct TradeStore {
    /// mint -> book. Per-curve mode: only mints that were `start`ed are tracked and `stop` frees them. Program-wide mode
    /// (`set_all(true)`): every coin the feed shows gets a book, `stop` only lets go of it and `evict` drops dead or graduated coins.
    inner: Mutex<HashMap<String, Book>>,
    all: std::sync::atomic::AtomicBool,
    /// Every accepted trade is also appended to the raw feed recording (SPEC 4f) when one is set.
    recorder: Mutex<Option<Arc<crate::recorder::Recorder>>>,
}

impl TradeStore {
    pub fn set_recorder(&self, r: Arc<crate::recorder::Recorder>) {
        *self.recorder.lock().unwrap() = Some(r);
    }
    pub fn recorder(&self) -> Option<Arc<crate::recorder::Recorder>> {
        self.recorder.lock().unwrap().clone()
    }
    /// Program-wide mode on or off. Turning it off drops every coin nobody holds.
    pub fn set_all(&self, on: bool) {
        self.all.store(on, std::sync::atomic::Ordering::Relaxed);
        if !on {
            self.inner.lock().unwrap().retain(|_, b| b.held);
        }
    }
    pub fn all_mode(&self) -> bool {
        self.all.load(std::sync::atomic::Ordering::Relaxed)
    }
    pub fn add(&self, t: Trade) {
        let key = dedup_key(&t);
        let all = self.all_mode();
        let accepted = {
            let mut g = self.inner.lock().unwrap();
            let book = if all { Some(g.entry(t.mint.clone()).or_default()) } else { g.get_mut(&t.mint) };
            match book {
                Some(b) if !b.seen.contains(&key) => {
                    b.seen.insert(key);
                    b.life.on_trade(&t);
                    b.trades.push(t.clone());
                    if b.trades.len() > crate::lifecycle::MAX_TRADES_PER_COIN {
                        // drop the oldest tenth in one go (amortised O(1) per trade)
                        let n = crate::lifecycle::MAX_TRADES_PER_COIN / 10;
                        for old in b.trades.drain(..n) {
                            b.seen.remove(&dedup_key(&old));
                        }
                    }
                    true
                }
                _ => false,
            }
        };
        if accepted {
            if let Some(r) = self.recorder() {
                r.record_trade(&t);
            }
        }
    }
    /// The last `n` (time, price) points of a coin in slot order, copied without cloning any trade (the chart on open positions).
    pub fn price_ticks(&self, mint: &str, n: usize) -> Vec<[f64; 2]> {
        let g = self.inner.lock().unwrap();
        let Some(b) = g.get(mint) else { return vec![] };
        let from = b.trades.len().saturating_sub(n + n / 4);
        let mut v: Vec<(u64, i64, f64)> = b.trades[from..].iter().map(|t| (t.slot, t.recv_ms, t.price())).filter(|x| x.2 > 0.0).collect();
        v.sort_by_key(|x| (x.0, x.1));
        let skip = v.len().saturating_sub(n);
        v.into_iter().skip(skip).map(|x| [x.1 as f64, x.2]).collect()
    }
    /// Signatures already stored for a mint (backfill skips these).
    pub fn known_signatures(&self, mint: &str) -> HashSet<String> {
        self.inner.lock().unwrap().get(mint).map(|e| e.trades.iter().map(|t| t.signature.clone()).collect()).unwrap_or_default()
    }
    /// Newest trade (by slot, then arrival) of a tracked mint.
    pub fn last(&self, mint: &str) -> Option<Trade> {
        self.inner.lock().unwrap().get(mint).and_then(|e| e.trades.iter().max_by_key(|t| (t.slot, t.recv_ms)).cloned())
    }
    /// When the newest trade of a coin arrived (ms), None when the coin is unknown or has no trade. One map lookup, no copy.
    pub fn last_trade_ms(&self, mint: &str) -> Option<i64> {
        self.inner.lock().unwrap().get(mint).map(|b| b.life.last_ms).filter(|m| *m > 0)
    }
    pub fn start(&self, mint: &str) {
        self.inner.lock().unwrap().entry(mint.to_string()).or_default().held = true;
    }
    pub fn snapshot(&self, mint: &str) -> Vec<Trade> {
        self.inner.lock().unwrap().get(mint).map(|e| e.trades.clone()).unwrap_or_default()
    }
    pub fn stop(&self, mint: &str) {
        let mut g = self.inner.lock().unwrap();
        if self.all_mode() {
            if let Some(b) = g.get_mut(mint) {
                b.held = false;
            }
        } else {
            g.remove(mint);
        }
    }
    /// Coins with a book right now.
    pub fn active(&self) -> usize {
        self.inner.lock().unwrap().len()
    }
    /// Coins that something holds (watches, positions).
    pub fn held(&self) -> usize {
        self.inner.lock().unwrap().values().filter(|b| b.held).count()
    }
    /// The lifecycle state of a coin.
    pub fn life(&self, mint: &str) -> Option<crate::lifecycle::CoinLife> {
        self.inner.lock().unwrap().get(mint).map(|b| b.life.clone())
    }
    /// The numbers of a coin's lifecycle without copying its price history or buyer set.
    pub fn life_light(&self, mint: &str, now: i64) -> Option<LifeLight> {
        let g = self.inner.lock().unwrap();
        let l = &g.get(mint)?.life;
        Some(LifeLight { trades: l.trades, buys: l.buys, sells: l.sells, first_ms: l.first_ms, last_ms: l.last_ms, last_price: l.last_price, peak_price: l.peak_price, first_price: l.prices.front().map(|p| p.1).unwrap_or(0.0), real_sol: l.real_sol, graduated: l.graduated, version: l.version, unique_buyers: l.unique_buyers(), flow60: l.net_flow(now, 60), flow300: l.net_flow(now, 300) })
    }
    /// Version counter of one coin (moves on every accepted trade). None when the coin is not stored.
    pub fn life_version(&self, mint: &str) -> Option<u64> {
        self.inner.lock().unwrap().get(mint).map(|b| b.life.version)
    }
    /// (mint, version) of every coin, for the lifecycle loop to see which coins moved.
    pub fn versions(&self) -> Vec<(String, u64)> {
        self.inner.lock().unwrap().iter().map(|(m, b)| (m.clone(), b.life.version)).collect()
    }
    /// Drop dead (30 min silent) and graduated coins nobody holds, then the longest-silent ones over `MAX_COINS`. Returns how many went.
    pub fn evict(&self, now: i64) -> usize {
        self.evict_collect(now).0
    }

    /// Like `evict`, and also returns what each dropped coin was (when it launched, how far it got), for the market mode's trench history.
    pub fn evict_collect(&self, now: i64) -> (usize, Vec<crate::market_mode::TrenchCoin>) {
        let mut g = self.inner.lock().unwrap();
        let before = g.len();
        let mut gone: Vec<crate::market_mode::TrenchCoin> = vec![];
        for (m, b) in g.iter() {
            if !b.held && (b.life.evictable(now) || (b.life.trades == 0 && now - b.life.last_ms > crate::lifecycle::DEAD_MS)) && b.life.trades > 0 {
                gone.push(crate::market_mode::TrenchCoin { mint: m.clone(), created_ms: b.life.first_ms, peak_real_sol: b.life.peak_real_sol, peak_mcap_sol: b.life.peak_price * crate::pump::SUPPLY_TOKENS });
            }
        }
        g.retain(|_, b| b.held || !(b.life.evictable(now) || (b.life.trades == 0 && now - b.life.last_ms > crate::lifecycle::DEAD_MS)));
        if g.len() > crate::lifecycle::MAX_COINS {
            let mut by_age: Vec<(i64, String)> = g.iter().filter(|(_, b)| !b.held).map(|(m, b)| (b.life.last_ms, m.clone())).collect();
            by_age.sort();
            let extra = g.len() - crate::lifecycle::MAX_COINS;
            for (_, m) in by_age.into_iter().take(extra) {
                g.remove(&m);
            }
        }
        // the total number of stored trades is bounded too: the longest-silent coins go first, then the oldest trades of the busiest ones
        let total: usize = g.values().map(|b| b.trades.len()).sum();
        if total > crate::lifecycle::MAX_TOTAL_TRADES {
            let mut over = total - crate::lifecycle::MAX_TOTAL_TRADES;
            let mut by_age: Vec<(i64, String)> = g.iter().filter(|(_, b)| !b.held).map(|(m, b)| (b.life.last_ms, m.clone())).collect();
            by_age.sort();
            for (_, m) in by_age {
                if over == 0 {
                    break;
                }
                if let Some(b) = g.remove(&m) {
                    over = over.saturating_sub(b.trades.len());
                }
            }
            if over > 0 {
                // still over (coins nobody lets go of): keep the newest 1500 trades of each big coin
                for b in g.values_mut() {
                    if b.trades.len() > 1500 {
                        let drop = b.trades.len() - 1500;
                        for old in b.trades.drain(..drop) {
                            b.seen.remove(&dedup_key(&old));
                        }
                    }
                }
            }
        }
        (before - g.len(), gone)
    }

    /// Stored trades across every coin (for the Resource use line and the load test).
    pub fn total_trades(&self) -> usize {
        self.inner.lock().unwrap().values().map(|b| b.trades.len()).sum()
    }

    /// How far a coin is under its peak price now (percent), without copying its trades. None when the coin is unknown.
    pub fn drop_from_peak_pct(&self, mint: &str) -> Option<f64> {
        let g = self.inner.lock().unwrap();
        let l = &g.get(mint)?.life;
        if l.peak_price > 0.0 && l.last_price > 0.0 { Some(((1.0 - l.last_price / l.peak_price) * 100.0).max(0.0)) } else { None }
    }

    /// Arrival time of the newest buy of a coin (0 when none).
    pub fn last_buy_ms(&self, mint: &str) -> i64 {
        let g = self.inner.lock().unwrap();
        g.get(mint).map(|b| b.trades.iter().rev().filter(|t| t.is_buy).map(|t| t.recv_ms).max().unwrap_or(0)).unwrap_or(0)
    }

    /// Light per-coin numbers for the meta clustering, for every coin that launched at or after `since_ms` (one pass under the lock).
    pub fn meta_stats(&self, now: i64, since_ms: i64) -> Vec<(String, crate::meta::CoinEntry)> {
        let g = self.inner.lock().unwrap();
        let mut out = vec![];
        for (m, b) in g.iter() {
            let l = &b.life;
            if l.trades == 0 || l.first_ms < since_ms {
                continue;
            }
            let (mut vol, mut recent, mut before) = (0.0, 0u32, 0u32);
            for t in b.trades.iter() {
                vol += t.sol;
                if t.is_buy {
                    let age = now - t.recv_ms;
                    if age <= 120_000 {
                        recent += 1;
                    } else if age <= 240_000 {
                        before += 1;
                    }
                }
            }
            let ago = l.prices.iter().rev().find(|p| now - p.0 >= 120_000).map(|p| p.1).unwrap_or(0.0);
            out.push((
                m.clone(),
                crate::meta::CoinEntry { mint: m.clone(), t0: l.first_ms, mcap_sol: l.last_price * crate::pump::SUPPLY_TOKENS, peak_mcap_sol: l.peak_price * crate::pump::SUPPLY_TOKENS, volume_sol: vol, buys_recent: recent, buys_before: before, price_now: l.last_price, price_2m_ago: ago, ..Default::default() },
            ));
        }
        out
    }
}

pub const SLOT_BYTES: &str = "slot clock";
pub const OTHER_BYTES: &str = "other";
const MAX_BYTE_OWNERS: usize = 400;

/// What the feed knows about the coins it has a confirmed per-coin subscription for. The exit loop reads this to decide whether
/// silence can be trusted (it can only when the subscription is confirmed) and to read at once when a notification about a held
/// curve carried no trade we could decode.
#[derive(Default)]
struct HeldSubs {
    /// subscription id -> mint
    by_sub: HashMap<u64, String>,
    /// mint -> (subscription id, when confirmed, when last marked dirty; 0 = never)
    coins: HashMap<String, (u64, i64, i64)>,
}

/// What the trade feed has been doing, for the health line (Memecoin Monitor node and Settings > Connections).
#[derive(Default)]
pub struct FeedStats {
    pub trades_total: std::sync::atomic::AtomicU64,
    pub notifications: std::sync::atomic::AtomicU64,
    pub sub_acks: std::sync::atomic::AtomicU64,
    pub sub_errors: std::sync::atomic::AtomicU64,
    /// Subscriptions the node has confirmed on the current connection.
    pub subs_active: std::sync::atomic::AtomicUsize,
    /// Coins we asked to watch.
    pub subs_wanted: std::sync::atomic::AtomicUsize,
    pub last_trade_ms: std::sync::atomic::AtomicI64,
    /// Bytes of WebSocket text received (Helius meters streams by data volume: 20 credits per MB, verified 2026-11).
    pub bytes_total: std::sync::atomic::AtomicU64,
    /// When the first byte was counted (ms), for the data rate.
    pub bytes_since_ms: std::sync::atomic::AtomicI64,
    /// Log messages skipped by the cheap pre-check (no pump.fun TradeEvent in them) without JSON parsing.
    pub skipped_cheap: std::sync::atomic::AtomicU64,
    /// Program-wide subscription confirmed on the current connection.
    pub program_sub: std::sync::atomic::AtomicBool,
    held: Mutex<HeldSubs>,
    /// Stream bytes today by coin (mint), slot clock and everything else: (local day, bytes by owner).
    bytes_by: Mutex<(i64, HashMap<String, u64>)>,
    /// When the last notification (a log or a slot update) arrived.
    pub last_data_ms: std::sync::atomic::AtomicI64,
    recent: Mutex<std::collections::VecDeque<i64>>,
    last_error: Mutex<String>,
    /// Today's estimated Helius credits (shared with the `Rpc` that made the feed, so stream data and calls add up in one place).
    pub meter: Arc<crate::credits::CreditMeter>,
    /// (when, bytes then, smoothed bytes a second): the stream's current rate, for the daily budget.
    rate: Mutex<(i64, u64, f64)>,
    /// Trades decoded per minute for the last hour: (minute number, count).
    per_minute: Mutex<std::collections::VecDeque<(i64, u32)>>,
}

impl FeedStats {
    /// The node confirmed the subscription `sub` for a coin's curve.
    pub fn sub_confirmed(&self, mint: &str, sub: u64, now: i64) {
        let mut g = self.held.lock().unwrap();
        if let Some((old, _, _)) = g.coins.insert(mint.to_string(), (sub, now, 0)) {
            g.by_sub.remove(&old);
        }
        g.by_sub.insert(sub, mint.to_string());
    }
    /// The coin is not subscribed any more.
    pub fn sub_dropped(&self, mint: &str) {
        let mut g = self.held.lock().unwrap();
        if let Some((sub, _, _)) = g.coins.remove(mint) {
            g.by_sub.remove(&sub);
        }
    }
    /// The connection is gone (or new, or in another mode): nothing is confirmed any more.
    pub fn subs_reset(&self) {
        let mut g = self.held.lock().unwrap();
        g.by_sub.clear();
        g.coins.clear();
    }
    /// (confirmed at, last marked dirty at) of a coin's confirmed subscription.
    pub fn sub_state(&self, mint: &str) -> Option<(i64, i64)> {
        self.held.lock().unwrap().coins.get(mint).map(|c| (c.1, c.2))
    }
    /// The coin a subscription id belongs to.
    fn mint_of_sub(&self, sub: u64) -> Option<String> {
        self.held.lock().unwrap().by_sub.get(&sub).cloned()
    }
    /// Count the bytes of one stream message against what it was for (a mint, `SLOT_BYTES` or `OTHER_BYTES`).
    fn add_bytes(&self, owner: &str, n: usize, now: i64) {
        let day = crate::timefmt::local_day_start(now);
        let mut g = self.bytes_by.lock().unwrap();
        if g.0 != day {
            *g = (day, HashMap::new());
        }
        if let Some(v) = g.1.get_mut(owner) {
            *v += n as u64;
            return;
        }
        if g.1.len() >= MAX_BYTE_OWNERS {
            // keep the big ones: the smaller half is folded into "other"
            let mut all: Vec<(String, u64)> = g.1.drain().collect();
            all.sort_by(|a, b| b.1.cmp(&a.1));
            let folded: u64 = all.split_off(MAX_BYTE_OWNERS / 2).iter().map(|x| x.1).sum();
            g.1.extend(all);
            *g.1.entry(OTHER_BYTES.to_string()).or_default() += folded;
        }
        *g.1.entry(owner.to_string()).or_default() += n as u64;
    }
    /// Today's stream bytes: (slot clock, everything not tied to a coin, the `top` biggest coins). Counted since the app started.
    pub fn bytes_today(&self, now: i64, top: usize) -> (u64, u64, Vec<(String, u64)>) {
        let g = self.bytes_by.lock().unwrap();
        if g.0 != crate::timefmt::local_day_start(now) {
            return (0, 0, vec![]);
        }
        let get = |k: &str| g.1.get(k).copied().unwrap_or(0);
        let mut coins: Vec<(String, u64)> = g.1.iter().filter(|(k, _)| *k != SLOT_BYTES && *k != OTHER_BYTES).map(|(k, v)| (k.clone(), *v)).collect();
        coins.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        coins.truncate(top);
        (get(SLOT_BYTES), get(OTHER_BYTES), coins)
    }
    /// Something happened on this coin's curve that we could not read as a trade: the price may have changed unseen.
    pub fn mark_dirty(&self, mint: &str, now: i64) {
        if let Some(c) = self.held.lock().unwrap().coins.get_mut(mint) {
            c.2 = now;
        }
    }
    /// Bytes a second the WebSocket carries now (smoothed over about a minute; read at most every 5 seconds).
    pub fn bytes_per_sec(&self, now: i64) -> f64 {
        use std::sync::atomic::Ordering::Relaxed;
        let total = self.bytes_total.load(Relaxed);
        let mut g = self.rate.lock().unwrap();
        if g.0 == 0 || now < g.0 {
            *g = (now, total, g.2);
            return g.2;
        }
        let dt = now - g.0;
        if dt >= 5_000 {
            let inst = total.saturating_sub(g.1) as f64 / (dt as f64 / 1000.0);
            let a = (dt as f64 / 60_000.0).min(1.0);
            g.2 = if g.2 == 0.0 { inst } else { g.2 + (inst - g.2) * a };
            g.0 = now;
            g.1 = total;
        }
        g.2
    }
    /// Trades decoded in the last `minutes` minutes (at most 60).
    pub fn trades_last_minutes(&self, now: i64, minutes: i64) -> u64 {
        let m = now.div_euclid(60_000);
        self.per_minute.lock().unwrap().iter().filter(|(k, _)| m - *k < minutes).map(|(_, n)| *n as u64).sum()
    }
    pub fn record_trade(&self, now: i64) {
        use std::sync::atomic::Ordering::Relaxed;
        {
            let m = now.div_euclid(60_000);
            let mut b = self.per_minute.lock().unwrap();
            match b.back_mut() {
                Some((k, n)) if *k == m => *n += 1,
                _ => b.push_back((m, 1)),
            }
            while b.front().is_some_and(|(k, _)| m - *k >= 60) {
                b.pop_front();
            }
        }
        self.trades_total.fetch_add(1, Relaxed);
        self.last_trade_ms.store(now, Relaxed);
        let mut g = self.recent.lock().unwrap();
        g.push_back(now);
        while g.front().map_or(false, |t| now - *t > 300_000) {
            g.pop_front();
        }
    }
    /// Trades decoded in the last `window_ms`.
    pub fn trades_within(&self, now: i64, window_ms: i64) -> u32 {
        self.recent.lock().unwrap().iter().filter(|t| now - **t <= window_ms).count() as u32
    }
    /// Data received per day at the rate seen so far (MB), and what that costs on Helius (20 credits per MB, 2026-11 pricing).
    pub fn data_rate(&self, now: i64) -> (f64, f64) {
        use std::sync::atomic::Ordering::Relaxed;
        let since = self.bytes_since_ms.load(Relaxed);
        let span = (now - since).max(1) as f64;
        if since == 0 || span < 30_000.0 {
            return (0.0, 0.0);
        }
        let mb_day = self.bytes_total.load(Relaxed) as f64 / 1e6 * 86_400_000.0 / span;
        (mb_day, mb_day * HELIUS_CREDITS_PER_MB)
    }
    pub fn set_error(&self, e: &str) {
        self.sub_errors.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        *self.last_error.lock().unwrap() = e.to_string();
    }
    pub fn last_error(&self) -> String {
        self.last_error.lock().unwrap().clone()
    }
}

enum FeedCmd {
    Sub { mint: String, curve: String },
    Unsub { mint: String },
    /// Switch between one program-wide subscription (true) and one subscription per bonding curve (false).
    Mode(bool),
}

/// Helius meters every WebSocket stream by uncompressed data: 2 credits per 0.1 MB (20 per MB), 1 credit per connection.
/// The free plan has 1,000,000 credits a month (helius.dev docs, checked 2026-11-28).
pub const HELIUS_CREDITS_PER_MB: f64 = 20.0;
pub const HELIUS_FREE_CREDITS_PER_MONTH: f64 = 1_000_000.0;

/// Request id of the program-wide `logsSubscribe {mentions:[pump program]}`.
pub const PROGRAM_SUB_ID: u64 = 7;
/// Base64 of the first 6 bytes of the TradeEvent discriminator: every pump.fun trade data line starts with it. A message without
/// it holds no trade, so it is skipped before any JSON parsing (most cheap filtering at 100+ messages a second).
pub const TRADE_B64_PREFIX: &str = "Program data: vdt/007m";

#[derive(Clone)]
pub struct TradeFeed {
    tx: mpsc::UnboundedSender<FeedCmd>,
    /// New WebSocket endpoint (hot swap). The feed task reconnects at once when it changes.
    url_tx: tokio::sync::watch::Sender<String>,
    pub store: Arc<TradeStore>,
    pub connected: Arc<std::sync::atomic::AtomicBool>,
    /// When the current connection was established (ms), 0 while disconnected. Trades in a gap are lost.
    pub connected_since_ms: Arc<std::sync::atomic::AtomicI64>,
    pub stats: Arc<FeedStats>,
}

impl TradeFeed {
    /// Start the background task. `ws_url` is the RPC's WebSocket URL.
    pub fn spawn(ws_url: String, rpc: Option<Arc<Rpc>>, log: Arc<dyn Fn(String) + Send + Sync>) -> TradeFeed {
        let (tx, rx) = mpsc::unbounded_channel();
        let store = Arc::new(TradeStore::default());
        let connected = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let since = Arc::new(std::sync::atomic::AtomicI64::new(0));
        let (url_tx, url_rx) = tokio::sync::watch::channel(ws_url);
        let stats = Arc::new(FeedStats { meter: rpc.as_ref().map(|r| r.meter.clone()).unwrap_or_default(), ..Default::default() });
        tokio::spawn(feed_task(url_rx, rx, store.clone(), connected.clone(), since.clone(), stats.clone(), rpc, log));
        TradeFeed { tx, url_tx, store, connected, connected_since_ms: since, stats }
    }
    /// Point the live trade feed at a new endpoint. Existing subscriptions are re-sent after the reconnect.
    pub fn set_ws_url(&self, ws_url: &str) {
        self.url_tx.send_if_modified(|u| {
            if u != ws_url {
                *u = ws_url.to_string();
                true
            } else {
                false
            }
        });
    }
    /// A feed with no network task: trades are pushed into `store` by hand (scripted replay and tests).
    pub fn offline() -> TradeFeed {
        let (tx, _rx) = mpsc::unbounded_channel();
        let (url_tx, _) = tokio::sync::watch::channel(String::new());
        TradeFeed { tx, url_tx, store: Arc::new(TradeStore::default()), connected: Arc::new(std::sync::atomic::AtomicBool::new(true)), connected_since_ms: Arc::new(std::sync::atomic::AtomicI64::new(0)), stats: Arc::new(FeedStats::default()) }
    }
    /// Program-wide mode (every pump.fun trade on one subscription) on or off. Reconnects the feed when it changes.
    pub fn set_all_trades(&self, on: bool) {
        if self.store.all_mode() != on {
            self.store.set_all(on);
            let _ = self.tx.send(FeedCmd::Mode(on));
        }
    }
    pub fn all_trades(&self) -> bool {
        self.store.all_mode()
    }
    pub fn subscribe(&self, mint: &str, curve: &str) {
        self.store.start(mint);
        self.stats.subs_wanted.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let _ = self.tx.send(FeedCmd::Sub { mint: mint.into(), curve: curve.into() });
    }
    pub fn unsubscribe(&self, mint: &str) {
        self.store.stop(mint);
        let _ = self.stats.subs_wanted.fetch_update(std::sync::atomic::Ordering::Relaxed, std::sync::atomic::Ordering::Relaxed, |n| Some(n.saturating_sub(1)));
        let _ = self.tx.send(FeedCmd::Unsub { mint: mint.into() });
    }
}

/// Per-connection bookkeeping: which subscribe request belongs to which coin, and which subscriptions the node confirmed.
#[derive(Default)]
pub struct FeedSession {
    /// request id -> (mint, when sent, resends so far)
    pub pending: HashMap<u64, (String, Instant, u8)>,
    /// mint -> subscription id
    pub subs: HashMap<String, u64>,
    pub next_id: u64,
    /// Slot clock of this connection (the liveness watchdog).
    pub slots: SlotWatch,
}

/// One text message from the RPC WebSocket: a `logsNotification` (decode trades into the store), a subscribe
/// confirmation, or an error. Everything the feed learns goes through here, so tests drive the real path.
pub fn on_ws_text(text: &str, now: i64, want: &HashMap<String, String>, store: &TradeStore, stats: &FeedStats, sess: &mut FeedSession, log: &dyn Fn(String)) {
    use std::sync::atomic::Ordering::Relaxed;
    stats.bytes_total.fetch_add(text.len() as u64, Relaxed);
    stats.meter.add_ws_bytes(text.len() as u64, now);
    let _ = stats.bytes_since_ms.compare_exchange(0, now, Relaxed, Relaxed);
    // cheap pre-check: a log message with no pump.fun TradeEvent line is counted and dropped without parsing
    if !text.contains(TRADE_B64_PREFIX) && text.contains("\"logsNotification\"") {
        stats.notifications.fetch_add(1, Relaxed);
        stats.skipped_cheap.fetch_add(1, Relaxed);
        stats.last_data_ms.store(now, Relaxed);
        sess.slots.on_data(now);
        let owner = sub_id_of(text).and_then(|s| stats.mint_of_sub(s));
        stats.add_bytes(owner.as_deref().unwrap_or(OTHER_BYTES), text.len(), now);
        // a held curve was touched and no trade line arrived (a truncated or dropped log looks like this): read the price now.
        // A failed transaction changes nothing on chain, so it is not a reason to read.
        if !text.contains("\"err\":{") && !text.contains("\"err\":\"") {
            if let Some(mint) = owner {
                stats.mark_dirty(&mint, now);
            }
        }
        return;
    }
    let Ok(v) = serde_json::from_str::<Value>(text) else { return };
    if v["method"] != "logsNotification" {
        stats.add_bytes(if v["method"] == "slotNotification" { SLOT_BYTES } else { OTHER_BYTES }, text.len(), now);
    }
    if v["id"].as_u64() == Some(PROGRAM_SUB_ID) {
        if v["result"].is_u64() {
            stats.program_sub.store(true, Relaxed);
            stats.sub_acks.fetch_add(1, Relaxed);
            stats.subs_active.store(1, Relaxed);
        } else if v["error"].is_object() {
            let msg = mask(&v["error"].to_string());
            log(format!("trade feed: the node refused the program-wide subscription ({msg})"));
            stats.set_error(&format!("program-wide subscription refused: {msg}"));
        }
        return;
    }
    if v["method"] == "slotNotification" {
        stats.last_data_ms.store(now, Relaxed);
        sess.slots.on_slot(now);
        return;
    }
    if v["id"].as_u64() == Some(SLOT_SUB_ID) {
        // the answer to slotSubscribe: a refusal only switches the watchdog off, it is not a trade-feed error
        if v["error"].is_object() {
            sess.slots.disable();
            log(format!("trade feed: the node refused slotSubscribe ({}), liveness watchdog off", mask(&v["error"]["message"].to_string())));
        } else if let Some(id) = v["result"].as_u64() {
            sess.slots.on_subscribed(id);
        }
        return;
    }
    if v["method"] == "logsNotification" {
        stats.notifications.fetch_add(1, Relaxed);
        stats.last_data_ms.store(now, Relaxed);
        sess.slots.on_data(now);
        let trades = trades_from_logs_notification(&v, now);
        let held = v["params"]["subscription"].as_u64().and_then(|s| stats.mint_of_sub(s));
        // on the program-wide feed the coin is only known from the trade itself
        let owner = held.as_deref().or_else(|| trades.first().map(|t| t.mint.as_str()));
        stats.add_bytes(owner.unwrap_or(OTHER_BYTES), text.len(), now);
        if let Some(mint) = held {
            let result = &v["params"]["result"]["value"];
            let truncated = result["logs"].as_array().is_some_and(|a| a.iter().any(|l| l.as_str().is_some_and(|l| l.contains("Log truncated"))));
            if result["err"].is_null() && (truncated || !trades.iter().any(|t| t.mint == mint)) {
                stats.mark_dirty(&mint, now);
            }
        }
        for tr in trades {
            stats.record_trade(now);
            store.add(tr);
        }
    } else if let (Some(id), Some(sub)) = (v["id"].as_u64(), v["result"].as_u64()) {
        if let Some((mint, _, _)) = sess.pending.remove(&id) {
            stats.sub_acks.fetch_add(1, Relaxed);
            if want.contains_key(&mint) {
                stats.sub_confirmed(&mint, sub, now);
                sess.subs.insert(mint, sub);
            }
            stats.subs_active.store(sess.subs.len(), Relaxed);
        }
    } else if v["error"].is_object() {
        let msg = mask(&v["error"].to_string());
        // a failed subscribe must not stay "pending" forever
        if let Some(id) = v["id"].as_u64() {
            sess.pending.remove(&id);
        }
        if stats.sub_errors.load(Relaxed) < 5 {
            log(format!("trade feed: rpc said {msg}"));
        }
        stats.set_error(&msg);
    }
}

async fn feed_task(
    mut url_rx: tokio::sync::watch::Receiver<String>,
    mut rx: mpsc::UnboundedReceiver<FeedCmd>,
    store: Arc<TradeStore>,
    connected: Arc<std::sync::atomic::AtomicBool>,
    since: Arc<std::sync::atomic::AtomicI64>,
    stats: Arc<FeedStats>,
    rpc: Option<Arc<Rpc>>,
    log: Arc<dyn Fn(String) + Send + Sync>,
) {
    use std::sync::atomic::Ordering;
    let mut want: HashMap<String, String> = HashMap::new(); // mint -> curve
    let mut all = store.all_mode();
    let mut backoff = 1u64;
    // when the last message arrived on the previous connection (0 = none yet): the start of a gap
    let mut last_msg_ms = 0i64;
    loop {
        let ws_url = url_rx.borrow_and_update().clone();
        let mut ws = match connect_wss(&ws_url).await {
            Ok(w) => w,
            Err(e) => {
                log(format!("trade feed: connect failed ({}), retry in {backoff}s", mask(&e)));
                stats.set_error(&format!("could not connect: {}", mask(&e)));
                tokio::time::sleep(jittered(backoff)).await;
                backoff = (backoff * 2).min(60);
                // keep draining commands so the queue does not grow
                while let Ok(c) = rx.try_recv() {
                    if let FeedCmd::Mode(m) = c {
                        all = m;
                    } else {
                        apply_cmd(&mut want, c);
                    }
                }
                continue;
            }
        };
        stats.meter.add_connect(now_ms());
        let connected_at = Instant::now();
        connected.store(true, Ordering::Relaxed);
        since.store(now_ms(), Ordering::Relaxed);
        log("trade feed: connected".into());
        let mut sess = FeedSession { next_id: 100, slots: SlotWatch::started(now_ms()), ..Default::default() };
        stats.subs_active.store(0, Ordering::Relaxed);
        stats.program_sub.store(false, Ordering::Relaxed);
        stats.subs_reset();
        let _ = ws.send(Message::Text(json!({"jsonrpc":"2.0","id":SLOT_SUB_ID,"method":"slotSubscribe"}).to_string())).await;
        // what we missed while the socket was down: record the gap and read the missed trades of every watched coin
        if last_msg_ms > 0 && !want.is_empty() {
            let now = now_ms();
            if let Some(r) = store.recorder() {
                r.record_gap(last_msg_ms, now, "trade feed reconnected");
            }
            if let Some(rpc) = rpc.clone() {
                spawn_backfill(rpc, store.clone(), want.clone(), stats.clone(), log.clone());
            }
        }
        if all {
            let _ = ws.send(Message::Text(sub_msg(PROGRAM_SUB_ID, crate::pump::PUMP_PROGRAM))).await;
            log("trade feed: watching every pump.fun trade on one program-wide subscription".into());
        }
        for (mint, curve) in want.clone().into_iter().filter(|_| !all) {
            sess.next_id += 1;
            sess.pending.insert(sess.next_id, (mint, Instant::now(), 0));
            let _ = ws.send(Message::Text(sub_msg(sess.next_id, &curve))).await;
        }
        let mut ping = tokio::time::interval(Duration::from_secs(30));
        let mut resub = tokio::time::interval(Duration::from_secs(5));
        let mut dog = tokio::time::interval(Duration::from_secs(1));
        let mut swapped = false;
        let end: String = loop {
            tokio::select! {
                _ = url_rx.changed() => { swapped = true; break "endpoint changed".into(); }
                cmd = rx.recv() => {
                    let Some(cmd) = cmd else { return };
                    match cmd {
                        FeedCmd::Mode(m) => { all = m; swapped = true; break "feed mode changed".into(); }
                        FeedCmd::Sub { mint, curve } => {
                            want.insert(mint.clone(), curve.clone());
                            if all { continue; }
                            sess.next_id += 1;
                            sess.pending.insert(sess.next_id, (mint, Instant::now(), 0));
                            if ws.send(Message::Text(sub_msg(sess.next_id, &curve))).await.is_err() { break "send failed".into(); }
                        }
                        FeedCmd::Unsub { mint } => {
                            want.remove(&mint);
                            stats.sub_dropped(&mint);
                            if let Some(id) = sess.subs.remove(&mint) {
                                stats.subs_active.store(sess.subs.len(), Ordering::Relaxed);
                                sess.next_id += 1;
                                let m = json!({"jsonrpc":"2.0","id":sess.next_id,"method":"logsUnsubscribe","params":[id]}).to_string();
                                let _ = ws.send(Message::Text(m)).await;
                            }
                        }
                    }
                }
                _ = resub.tick() => {
                    // A subscribe the node never answered (dropped message, busy node): send it again, up to 3 times.
                    let stale: Vec<u64> = sess.pending.iter().filter(|(_, (_, at, n))| at.elapsed() > Duration::from_secs(8) && *n < 3).map(|(id, _)| *id).collect();
                    for old in stale {
                        if let Some((mint, _, n)) = sess.pending.remove(&old) {
                            if let Some(curve) = want.get(&mint).cloned() {
                                sess.next_id += 1;
                                sess.pending.insert(sess.next_id, (mint, Instant::now(), n + 1));
                                if ws.send(Message::Text(sub_msg(sess.next_id, &curve))).await.is_err() { break; }
                            }
                        }
                    }
                    // anything that never got an answer after 3 resends is dropped, so the health line shows the gap
                    sess.pending.retain(|_, (m, at, n)| want.contains_key(m) && !(*n >= 3 && at.elapsed() > Duration::from_secs(8)));
                }
                _ = dog.tick() => {
                    if let Some(why) = sess.slots.check(now_ms()) { break why; }
                    let msg = match sess.slots.action(now_ms()) {
                        Some(SlotAction::Subscribe) => Some(json!({"jsonrpc":"2.0","id":SLOT_SUB_ID,"method":"slotSubscribe"})),
                        Some(SlotAction::Unsubscribe(id)) => {
                            sess.next_id += 1;
                            Some(json!({"jsonrpc":"2.0","id":sess.next_id,"method":"slotUnsubscribe","params":[id]}))
                        }
                        None => None,
                    };
                    if let Some(m) = msg {
                        if ws.send(Message::Text(m.to_string())).await.is_err() { break "send failed".into(); }
                    }
                }
                _ = ping.tick() => {
                    if ws.send(Message::Ping(vec![])).await.is_err() { break "ping failed".into(); }
                    log(format!("trade feed: {} subscriptions confirmed ({} wanted), {} log messages, {} trades decoded in total", sess.subs.len(), want.len(), stats.notifications.load(Ordering::Relaxed), stats.trades_total.load(Ordering::Relaxed)));
                }
                m = ws.next() => {
                    match m {
                        Some(Ok(Message::Text(t))) => { last_msg_ms = now_ms(); on_ws_text(&t, last_msg_ms, &want, &store, &stats, &mut sess, &*log) }
                        Some(Ok(Message::Close(_))) | None => break "closed by server".into(),
                        Some(Err(e)) => break mask(&e.to_string()),
                        _ => {}
                    }
                }
            }
        };
        connected.store(false, Ordering::Relaxed);
        since.store(0, Ordering::Relaxed);
        stats.subs_active.store(0, Ordering::Relaxed);
        stats.program_sub.store(false, Ordering::Relaxed);
        stats.subs_reset();
        if swapped {
            log(format!("trade feed: {end}, reconnecting now"));
            continue;
        }
        stats.set_error(&format!("connection lost: {end}"));
        // a connection that held for a minute was a healthy one: start the waits again from 1 s. One that dropped within a minute (a
        // flapping network, a laptop waking from sleep) backs off further each time, so a reconnect storm cannot burn credits on
        // subscribing, backfilling and connecting again and again.
        if connected_at.elapsed() >= Duration::from_secs(60) {
            backoff = 1;
        }
        log(format!("trade feed: disconnected ({end}), reconnecting in about {backoff}s"));
        tokio::time::sleep(jittered(backoff)).await;
        backoff = (backoff * 2).min(60);
    }
}

/// `secs` seconds plus up to 30% more, so many clients (or many reconnects) do not line up.
fn jittered(secs: u64) -> Duration {
    let ms = secs * 1000;
    let extra = (now_ms().unsigned_abs() ^ (ms << 7)) % (ms * 3 / 10 + 1);
    Duration::from_millis(ms + extra)
}

/// At most this many transactions are read per coin and per reconnect, and in total, so a reconnect cannot burn the RPC budget.
pub const BACKFILL_PER_COIN: usize = 12;
pub const BACKFILL_TOTAL: usize = 60;

/// Read the trades the live feed missed while it was down (`getSignaturesForAddress` on each watched curve, then
/// `getTransaction` for the ones we do not hold) and put them into the store, which drops repeats.
fn spawn_backfill(rpc: Arc<Rpc>, store: Arc<TradeStore>, want: HashMap<String, String>, stats: Arc<FeedStats>, log: Arc<dyn Fn(String) + Send + Sync>) {
    tokio::spawn(async move {
        if stats.meter.level() >= crate::credits::Level::Saving {
            log("trade feed: reconnected, no backfill (the daily Helius budget is being saved)".into());
            return;
        }
        let mut budget = BACKFILL_TOTAL;
        let mut added = 0usize;
        for (mint, curve) in want {
            if budget == 0 {
                break;
            }
            let cap = BACKFILL_PER_COIN.min(budget);
            let known = store.known_signatures(&mint);
            let found = rpc.backfill_curve(&curve, &mint, &known, cap).await;
            budget = budget.saturating_sub(cap);
            for t in found {
                if !known.contains(&t.signature) {
                    stats.record_trade(now_ms());
                    store.add(t);
                    added += 1;
                }
            }
        }
        log(format!("trade feed: reconnected, backfilled {added} missed trade(s)"));
    });
}

fn apply_cmd(want: &mut HashMap<String, String>, c: FeedCmd) {
    match c {
        FeedCmd::Mode(_) => {}
        FeedCmd::Sub { mint, curve } => {
            want.insert(mint, curve);
        }
        FeedCmd::Unsub { mint } => {
            want.remove(&mint);
        }
    }
}

/// The subscription id of a notification, read from the text so a message that is dropped unparsed can still be attributed.
fn sub_id_of(text: &str) -> Option<u64> {
    let at = text.rfind("\"subscription\":")? + "\"subscription\":".len();
    let digits: String = text[at..].trim_start().chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse().ok()
}

fn sub_msg(id: u64, curve: &str) -> String {
    json!({"jsonrpc":"2.0","id":id,"method":"logsSubscribe","params":[{"mentions":[curve]},{"commitment":"processed"}]}).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pump::tests::REAL_SELL_B64;

    #[test]
    fn curve_account_layout_decodes() {
        let mut d = vec![0u8; 125];
        d[8..16].copy_from_slice(&(7_000_000_000_000_000u64).to_le_bytes()); // 7e9 tokens? no: 7e15 / 1e6 = 7e9
        d[16..24].copy_from_slice(&(45_500_000_000u64).to_le_bytes());
        d[32..40].copy_from_slice(&(15_500_000_000u64).to_le_bytes());
        d[48] = 1;
        let (c, done) = decode_curve_account(&d).unwrap();
        assert!((c.v_sol - 45.5).abs() < 1e-9 && (c.real_sol - 15.5).abs() < 1e-9 && (c.v_tokens - 7.0e9).abs() < 1.0);
        assert!(done);
        assert!(decode_curve_account(&d[..124]).is_err(), "under 125 bytes is not a curve account we can read");
    }

    fn curve_bytes(len: usize) -> Vec<u8> {
        let mut d = vec![0u8; len];
        d[8..16].copy_from_slice(&1_000_000_000_000_000u64.to_le_bytes());
        d[16..24].copy_from_slice(&60_000_000_000u64.to_le_bytes());
        d[32..40].copy_from_slice(&30_000_000_000u64.to_le_bytes());
        d
    }

    #[test]
    fn any_curve_account_length_from_125_to_206_decodes_and_missing_fields_read_as_zero() {
        for len in [125usize, 151, 166, 206] {
            let a = decode_curve_account_full(&curve_bytes(len)).unwrap_or_else(|e| panic!("{len}: {e}"));
            assert!((a.curve.real_sol - 30.0).abs() < 1e-9 && (a.curve.v_sol - 60.0).abs() < 1e-9, "{len}");
            assert!(!a.is_mayhem && !a.non_sol_quote && !a.is_holder_reward && !a.complete);
            assert_eq!(a.created_at_slot, 0);
            assert_eq!(a.len, len);
        }
        // longer than today's 206: still readable (a future upgrade only appends)
        assert!(decode_curve_account_full(&curve_bytes(240)).is_ok());
        assert!(decode_curve_account_full(&curve_bytes(124)).is_err());
    }

    #[test]
    fn curve_flags_mayhem_quote_mint_holder_rewards_and_creation_slot_are_read_at_the_idl_offsets() {
        let mut d = curve_bytes(206);
        d[81] = 1; // is_mayhem_mode
        d[83..115].copy_from_slice(&[5u8; 32]); // quote_mint = something that is not SOL
        d[124] = 1; // is_holder_reward
        d[166..174].copy_from_slice(&123_456_789u64.to_le_bytes());
        d[49..81].copy_from_slice(&[9u8; 32]);
        let a = decode_curve_account_full(&d).unwrap();
        assert!(a.is_mayhem && a.non_sol_quote && a.is_holder_reward);
        assert_eq!(a.created_at_slot, 123_456_789);
        assert_eq!(a.creator, bs58::encode([9u8; 32]).into_string());
        // wrapped SOL as the quote is still SOL
        let mut w = curve_bytes(206);
        w[83..115].copy_from_slice(&bs58::decode(crate::pump::WSOL_MINT).into_vec().unwrap());
        assert!(!decode_curve_account_full(&w).unwrap().non_sol_quote);
        // a curve that is complete (the synthetic migration state: every trade fails until migrate_v2)
        let mut c = curve_bytes(206);
        c[48] = 1;
        assert!(decode_curve_account_full(&c).unwrap().complete);
    }

    #[test]
    fn global_fee_fields_are_read_including_the_block_0_tax_at_1096() {
        let mut g = vec![0u8; 1104];
        g[105..113].copy_from_slice(&95u64.to_le_bytes());
        g[154..162].copy_from_slice(&30u64.to_le_bytes());
        g[997..1005].copy_from_slice(&10u64.to_le_bytes());
        let f = decode_global_fees(&g).unwrap();
        assert_eq!((f.fee_bps, f.creator_fee_bps, f.buyback_bps, f.block0_tax_bps), (95, 30, 10, 0));
        assert!((f.pump_pct_per_side() - 1.25).abs() < 1e-12, "95 + 30 bps is the 1.25% per side the model uses");
        g[1096..1104].copy_from_slice(&500u64.to_le_bytes());
        let f = decode_global_fees(&g).unwrap();
        assert_eq!(f.block0_tax_bps, 500);
        assert!((f.block0_pct() - 5.0).abs() < 1e-12);
        // the 1096-byte account from before the upgrade: the new field reads as 0
        let old = decode_global_fees(&g[..1096]).unwrap();
        assert_eq!(old.block0_tax_bps, 0);
        assert!(decode_global_fees(&g[..100]).is_err());
    }

    #[test]
    fn ws_url_derivation_and_masking() {
        let r = Rpc::new("https://mainnet.helius-rpc.com/?api-key=SECRETKEY", 5.0);
        assert_eq!(r.ws_url(), "wss://mainnet.helius-rpc.com/?api-key=SECRETKEY");
        assert!(!r.masked_url().contains("SECRETKEY"));
    }

    #[tokio::test]
    async fn limiter_spaces_calls() {
        let l = Limiter::new(20.0); // 50 ms apart
        let t = Instant::now();
        for _ in 0..5 {
            l.acquire().await;
        }
        assert!(t.elapsed() >= Duration::from_millis(190), "{:?}", t.elapsed());
    }

    #[tokio::test]
    async fn priority_never_waits_behind_the_normal_queue_and_normal_is_shed() {
        let l = Limiter::new(10.0); // 100 ms apart
        // fill the normal queue up to the cap (30 slots = 3 s)
        let mut taken = 0;
        while l.reserve(Some(MAX_QUEUE_WAIT)).await.is_some() {
            taken += 1;
            assert!(taken < 100);
        }
        assert!(taken >= 25 && taken <= 35, "{taken}");
        let t = Instant::now();
        l.acquire_priority().await;
        assert!(t.elapsed() < Duration::from_millis(50), "{:?}", t.elapsed());
        // a shed caller is refused at once
        let t = Instant::now();
        assert!(!l.try_acquire(Duration::from_secs(1)).await);
        assert!(t.elapsed() < Duration::from_millis(50));
    }

    #[tokio::test(start_paused = true)]
    async fn a_flood_of_exit_reads_slows_the_entry_lookups_but_never_starves_them() {
        // 40 open positions each reading their curve every second asked of a node limited to 6 calls a second: the entry lookups of new
        // coins (the normal queue) used to be pushed back behind every exit read and shed after 3 s, so no coin was ever checked
        let l = Arc::new(Limiter::new(6.0));
        let flood = {
            let l = l.clone();
            tokio::spawn(async move {
                for _ in 0..400 {
                    let l2 = l.clone();
                    tokio::spawn(async move {
                        l2.try_acquire_priority(MAX_PRIORITY_WAIT).await;
                    });
                    tokio::time::sleep(Duration::from_millis(25)).await;
                }
            })
        };
        let mut shed = 0;
        for _ in 0..9 {
            tokio::time::sleep(Duration::from_secs(1)).await;
            let t = Instant::now();
            if !l.try_acquire(MAX_QUEUE_WAIT).await {
                shed += 1;
            }
            assert!(t.elapsed() < Duration::from_secs(2), "an entry lookup waited {:?}", t.elapsed());
        }
        flood.await.unwrap();
        assert_eq!(shed, 0, "{shed} entry lookups were shed while exit reads flooded the limiter");
    }

    #[test]
    fn a_busy_or_limited_node_is_a_transient_error_and_an_answer_about_the_coin_is_not() {
        for e in ["rpc busy (queue full)", "rpc rate limited (429)", "rpc send: error sending request", "timed out", "mint account not visible after 8 polls"] {
            assert!(is_transient_node_error(e), "{e}");
        }
        for e in ["account is not a token mint", "rpc error: Invalid param: could not find account", "curve account too short (10 bytes, need at least 125)"] {
            assert!(!is_transient_node_error(e), "{e}");
        }
    }

    #[test]
    fn store_dedups_and_only_tracks_started_mints() {
        let s = TradeStore::default();
        let t = crate::pump::decode_trade_event(REAL_SELL_B64, 1, "sig1", 5).unwrap();
        s.add(t.clone()); // not started: dropped
        assert!(s.snapshot(&t.mint).is_empty());
        s.start(&t.mint);
        s.add(t.clone());
        s.add(t.clone()); // duplicate
        assert_eq!(s.snapshot(&t.mint).len(), 1);
        s.stop(&t.mint);
        assert_eq!(s.active(), 0);
    }

    fn notification(mint: &str, user: &str, is_buy: bool, sol: f64, v_sol: f64, v_tokens: f64, real_sol: f64, sig: &str) -> String {
        let b64 = crate::pump::tests::encode_trade_event(mint, user, is_buy, sol, sol * 1e5, v_sol, v_tokens, real_sol);
        json!({"jsonrpc":"2.0","method":"logsNotification","params":{"subscription":24040,"result":{"context":{"slot":300_000_001u64},"value":{"signature":sig,"err":null,"logs":[
            "Program 6EF8rrecthR5Dkzon8Nwu78hRvfCKubJ14M5uBEwF6P invoke [1]","Program log: Instruction: Buy", format!("Program data: {b64}"),"Program 6EF8rrecthR5Dkzon8Nwu78hRvfCKubJ14M5uBEwF6P success"]}}}}).to_string()
    }

    const PUMP: &str = "6EF8rrecthR5Dkzon8Nwu78hRvfCKubJ14M5uBEwF6P";
    const ROUTER: &str = "JUP6LkbZbjS1jKKwapdHNy74zcZ3tLUZoi5QNyVTaV4";

    /// A router transaction that calls pump.fun: the router prints a look-alike event while it is on top (ignored), pump.fun prints
    /// the real one.
    fn router_notification(mint: &str, user: &str, sol: f64, sig: &str) -> String {
        let real = crate::pump::tests::encode_trade_event(mint, user, true, sol, sol * 1e5, 31.0, 1.0e9, 1.0);
        let fake = crate::pump::tests::encode_trade_event(mint, user, true, 500.0, 5e7, 31.0, 1.0e9, 1.0);
        json!({"jsonrpc":"2.0","method":"logsNotification","params":{"subscription":7001,"result":{"context":{"slot":300_000_002u64},"value":{"signature":sig,"err":null,"logs":[
            format!("Program {ROUTER} invoke [1]"), format!("Program data: {fake}"),
            format!("Program {PUMP} invoke [2]"), "Program log: Instruction: Buy".to_string(), format!("Program data: {real}"), format!("Program {PUMP} success"),
            format!("Program {ROUTER} success")]}}}}).to_string()
    }

    /// A pump.fun transaction with no trade in it (a create or an account set-up): skipped by the cheap pre-check.
    fn no_trade_notification(sig: &str) -> String {
        json!({"jsonrpc":"2.0","method":"logsNotification","params":{"subscription":7001,"result":{"context":{"slot":300_000_003u64},"value":{"signature":sig,"err":null,"logs":[
            format!("Program {PUMP} invoke [1]"), "Program log: Instruction: Create".to_string(), format!("Program {PUMP} success")]}}}}).to_string()
    }

    #[test]
    fn the_program_wide_feed_decodes_every_coin_from_mixed_pump_and_router_logs() {
        let store = TradeStore::default();
        store.set_all(true);
        let stats = FeedStats::default();
        let mut sess = FeedSession::default();
        let want = HashMap::new(); // nothing subscribed per coin
        on_ws_text(&json!({"jsonrpc":"2.0","id":PROGRAM_SUB_ID,"result":7001}).to_string(), 1, &want, &store, &stats, &mut sess, &|_| {});
        assert!(stats.program_sub.load(std::sync::atomic::Ordering::Relaxed));
        let m1 = bs58::encode([1u8; 32]).into_string();
        let m2 = bs58::encode([2u8; 32]).into_string();
        let u = bs58::encode([9u8; 32]).into_string();
        for (i, text) in [
            notification(&m1, &u, true, 0.5, 31.0, 1.0e9, 1.0, "p1"),
            router_notification(&m2, &u, 1.0, "r1"),
            no_trade_notification("c1"),
            notification(&m1, &u, false, 0.2, 30.8, 1.01e9, 0.8, "p2"),
        ]
        .iter()
        .enumerate()
        {
            on_ws_text(text, 10 + i as i64, &want, &store, &stats, &mut sess, &|_| {});
        }
        assert_eq!(store.snapshot(&m1).len(), 2, "a coin nobody subscribed to is tracked on the program-wide feed");
        let r = store.snapshot(&m2);
        assert_eq!(r.len(), 1);
        assert!((r[0].sol - 1.0).abs() < 1e-9, "the router's look-alike 500 SOL event is not counted");
        assert_eq!(stats.notifications.load(std::sync::atomic::Ordering::Relaxed), 4);
        assert_eq!(stats.skipped_cheap.load(std::sync::atomic::Ordering::Relaxed), 1, "the no-trade message was never JSON-parsed");
        assert_eq!(stats.trades_total.load(std::sync::atomic::Ordering::Relaxed), 3);
        assert_eq!(store.held(), 0);
        assert!(stats.bytes_total.load(std::sync::atomic::Ordering::Relaxed) > 1000);
        let l = store.life(&m1).unwrap();
        assert_eq!((l.buys, l.sells, l.unique_buyers()), (1, 1, 1));
        // a refused program-wide subscription is a visible error
        let mut log = vec![];
        let logger = std::sync::Mutex::new(&mut log);
        on_ws_text(&json!({"jsonrpc":"2.0","id":PROGRAM_SUB_ID,"error":{"code":-32602,"message":"too many"}}).to_string(), 20, &want, &store, &stats, &mut sess, &|l| logger.lock().unwrap().push(l));
        assert!(stats.last_error().contains("program-wide subscription refused"));
    }

    #[test]
    fn the_per_curve_fallback_tracks_only_watched_coins_and_switching_drops_the_unheld_ones() {
        let store = TradeStore::default();
        let t = crate::pump::decode_trade_event(REAL_SELL_B64, 1, "sig1", 5).unwrap();
        store.add(t.clone());
        assert!(store.life(&t.mint).is_none(), "per-curve mode: an unwatched coin is ignored");
        store.set_all(true);
        store.add(t.clone());
        assert_eq!(store.snapshot(&t.mint).len(), 1);
        store.start("HELD");
        store.set_all(false);
        assert!(store.life(&t.mint).is_none(), "back to per-curve: coins nobody holds are dropped");
        assert!(store.life("HELD").is_some());
        // stop frees a coin at once in per-curve mode, but only lets go of it in program-wide mode
        store.stop("HELD");
        assert_eq!(store.active(), 0);
        store.set_all(true);
        store.start(&t.mint);
        store.add(t.clone());
        store.stop(&t.mint);
        assert_eq!(store.active(), 1);
        assert_eq!(sub_msg(PROGRAM_SUB_ID, PUMP), r#"{"id":7,"jsonrpc":"2.0","method":"logsSubscribe","params":[{"mentions":["6EF8rrecthR5Dkzon8Nwu78hRvfCKubJ14M5uBEwF6P"]},{"commitment":"processed"}]}"#);
    }

    fn tr_at(mint: &str, ms: i64, real: f64, i: usize) -> Trade {
        Trade { mint: mint.into(), user: format!("u{i}"), is_buy: true, sol: 0.1, tokens: 1.0, slot: i as u64, signature: format!("{mint}-{i}"), recv_ms: ms, v_sol: 30.0 + real, v_tokens: 1.0e9, real_sol: real, ..Default::default() }
    }

    #[test]
    fn dead_and_graduated_coins_are_evicted_unless_held_and_each_book_stays_bounded() {
        use crate::lifecycle::*;
        let s = TradeStore::default();
        s.set_all(true);
        let now = 100_000_000i64;
        s.add(tr_at("DEAD", now - DEAD_MS - 1, 1.0, 0));
        s.add(tr_at("LIVE", now - 60_000, 1.0, 0));
        s.add(tr_at("GRAD", now - GRADUATED_LINGER_MS - 1, 85.0, 0));
        s.add(tr_at("HELDDEAD", now - DEAD_MS - 1, 1.0, 0));
        s.start("HELDDEAD");
        assert_eq!(s.evict(now), 2);
        let mut left: Vec<String> = s.versions().into_iter().map(|v| v.0).collect();
        left.sort();
        assert_eq!(left, vec!["HELDDEAD", "LIVE"]);
        for i in 0..(MAX_TRADES_PER_COIN + 50) {
            s.add(tr_at("BUSY", now + i as i64, 2.0, i));
        }
        let n = s.snapshot("BUSY").len();
        assert!(n <= MAX_TRADES_PER_COIN && n > MAX_TRADES_PER_COIN * 8 / 10, "{n}");
        let l = s.life("BUSY").unwrap();
        assert_eq!(l.trades as usize, MAX_TRADES_PER_COIN + 50, "the lifecycle counts every trade even after old ones are dropped");
        // a dropped old trade arriving again (backfill) is still a duplicate for the newest ones only; the newest stay deduped
        s.add(tr_at("BUSY", now + 10, 2.0, MAX_TRADES_PER_COIN + 49));
        assert_eq!(s.snapshot("BUSY").len(), n);
    }

    /// Synthetic load: 100 pump.fun log messages a second for 10 minutes (60,000 messages, a fifth of them without a trade) over
    /// 3,000 coins, through the same `on_ws_text` the live feed uses. It must decode fast and keep memory bounded.
    #[test]
    fn a_synthetic_100_messages_a_second_load_stays_fast_and_bounded() {
        let store = TradeStore::default();
        store.set_all(true);
        let stats = FeedStats::default();
        let mut sess = FeedSession::default();
        let want = HashMap::new();
        let users: Vec<String> = (0..500u32).map(|i| bs58::encode({ let mut b = [7u8; 32]; b[..4].copy_from_slice(&i.to_le_bytes()); b }).into_string()).collect();
        let mints: Vec<String> = (0..3000u32).map(|i| bs58::encode({ let mut b = [3u8; 32]; b[..4].copy_from_slice(&i.to_le_bytes()); b }).into_string()).collect();
        let msgs: Vec<String> = (0..60_000usize)
            .map(|i| if i % 5 == 4 { no_trade_notification(&format!("n{i}")) } else if i % 7 == 0 { router_notification(&mints[i % 3000], &users[i % 500], 0.3, &format!("r{i}")) } else { notification(&mints[(i * 31) % 3000], &users[i % 500], i % 3 != 0, 0.2, 31.0, 1.0e9, 1.0, &format!("s{i}")) })
            .collect();
        let start = Instant::now();
        let t0 = 1_000_000_000i64;
        for (i, m) in msgs.iter().enumerate() {
            on_ws_text(m, t0 + i as i64 * 10, &want, &store, &stats, &mut sess, &|_| {});
        }
        let took = start.elapsed();
        // 600 s of real traffic must take a small part of that, even in an unoptimised test build
        assert!(took < Duration::from_secs(60), "{took:?}");
        eprintln!("synthetic load: 60000 messages in {took:?} ({:.0} msgs/s)", 60_000.0 / took.as_secs_f64());
        assert_eq!(stats.skipped_cheap.load(std::sync::atomic::Ordering::Relaxed), 12_000);
        let coins = store.active();
        assert!(coins > 2000 && coins <= 3000, "{coins}");
        // after the coins went quiet for 30 minutes, everything unheld is gone
        assert_eq!(store.evict(t0 + 600_000 + crate::lifecycle::DEAD_MS + 1), coins);
        assert_eq!(store.active(), 0);
    }

    /// The Helius path end to end without a network: subscribe confirmation, then logsNotification messages shaped like the
    /// node sends them, through the SAME function the live feed task uses, into the trade store, then the picker.
    #[test]
    fn replayed_logs_notifications_reach_the_picker_and_a_busy_coin_scores_high() {
        use crate::picker;
        let cfg = crate::Config::from_json(include_str!("../../config.json")).unwrap();
        let mint = bs58::encode([3u8; 32]).into_string();
        let curve = bs58::encode([4u8; 32]).into_string();
        let creator = bs58::encode([5u8; 32]).into_string();
        let store = TradeStore::default();
        let stats = FeedStats::default();
        let mut sess = FeedSession { next_id: 100, ..Default::default() };
        let mut want = HashMap::new();
        // subscribe immediately at launch (what Trader::hold_feed does), before any Scam Shield result
        let feed = TradeFeed::offline();
        feed.subscribe(&mint, &curve);
        store.start(&mint);
        want.insert(mint.clone(), curve.clone());
        sess.pending.insert(101, (mint.clone(), Instant::now(), 0));
        let log = |_: String| {};
        on_ws_text(r#"{"jsonrpc":"2.0","result":24040,"id":101}"#, 1, &want, &store, &stats, &mut sess, &log);
        assert_eq!(stats.subs_active.load(std::sync::atomic::Ordering::Relaxed), 1, "the node's confirmation is counted");

        let t0 = 1_800_000_000_000i64;
        // 2 early buyers, 6 buyers in the last 30 s, price rising from the 30 SOL launch curve to 45.5 SOL
        let plan: [(i64, f64, f64, f64); 8] = [(10, 1.0, 31.0, 0.9), (20, 1.0, 32.0, 2.0), (36, 1.0, 36.0, 6.0), (40, 1.0, 38.0, 8.0), (44, 1.0, 40.0, 10.0), (48, 1.0, 42.0, 12.0), (52, 1.0, 44.0, 14.0), (56, 1.0, 45.5, 15.5)];
        for (i, (sec, sol, v_sol, real)) in plan.iter().enumerate() {
            let user = bs58::encode([10u8 + i as u8; 32]).into_string();
            let v_tokens = 1_073_000_000_000.0 / v_sol * 30.0 / 1000.0 * 0.65; // any positive curve; mcap checked below
            let msg = notification(&mint, &user, true, *sol, *v_sol, v_tokens, *real, &format!("sig{i}"));
            on_ws_text(&msg, t0 + sec * 1000, &want, &store, &stats, &mut sess, &log);
        }
        assert_eq!(stats.trades_total.load(std::sync::atomic::Ordering::Relaxed), 8);
        assert_eq!(stats.trades_within(t0 + 61_000, 60_000), 8);
        assert_eq!(stats.last_trade_ms.load(std::sync::atomic::Ordering::Relaxed), t0 + 56_000);
        let trades = store.snapshot(&mint);
        assert_eq!(trades.len(), 8);
        let launch_price = 30.0 / 1_073_000_000.0;
        let obs = picker::observe(&trades, &creator, 0.0, launch_price, 0.0, 61.0, t0 + 61_000);
        assert_eq!((obs.buys, obs.unique_buyers, obs.buyers_30s), (8, 8, 6), "{obs:?}");
        assert!((obs.curve_sol - 15.5).abs() < 1e-9);
        let sc = picker::score(&obs, &cfg);
        assert!(sc.picked, "score {} gates {:?}", sc.score, sc.gates);

        // the same market, but the coin was never subscribed: nothing is stored, the coin scores 0
        let other = bs58::encode([6u8; 32]).into_string();
        let msg = notification(&other, &bs58::encode([99u8; 32]).into_string(), true, 1.0, 40.0, 7.0e8, 10.0, "x");
        on_ws_text(&msg, t0, &want, &store, &stats, &mut sess, &log);
        assert!(store.snapshot(&other).is_empty());
        let empty = picker::observe(&[], &creator, 0.0, launch_price, 0.0, 61.0, t0 + 61_000);
        assert_eq!(picker::score(&empty, &cfg).score, 0.0);
    }

    #[test]
    fn a_failed_subscribe_is_recorded_not_silent() {
        let store = TradeStore::default();
        let stats = FeedStats::default();
        let mut sess = FeedSession { next_id: 100, ..Default::default() };
        sess.pending.insert(101, ("M".into(), Instant::now(), 0));
        let want = HashMap::new();
        on_ws_text(r#"{"jsonrpc":"2.0","error":{"code":-32602,"message":"too many subscriptions for api-key=SECRETKEY"},"id":101}"#, 1, &want, &store, &stats, &mut sess, &|_| {});
        assert!(sess.pending.is_empty());
        assert!(stats.last_error().contains("too many subscriptions") && !stats.last_error().contains("SECRETKEY"), "{}", stats.last_error());
        assert_eq!(stats.subs_active.load(std::sync::atomic::Ordering::Relaxed), 0);
    }

    #[test]
    fn top_holders_come_from_owners_not_token_accounts() {
        let largest = json!({"value":[{"address":"ATA1","amount":"60000000000000","decimals":6},{"address":"ATA2","amount":"20000000000000","decimals":6},{"address":"ATA3","amount":"5000000000000","decimals":6}]});
        let multi = json!({"value":[{"data":{"parsed":{"info":{"owner":"CURVE"}}}},{"data":{"parsed":{"info":{"owner":"WALLET2"}}}},null]});
        let h = parse_top_holders(&largest, &multi, 1.0e15).unwrap();
        assert_eq!(h[0], Holder { owner: "CURVE".into(), pct: 6.0, insider: false });
        assert_eq!(h[1].owner, "WALLET2");
        assert!((h[1].pct - 2.0).abs() < 1e-9);
        assert_eq!(h[2].owner, "ATA3", "an unreadable account is kept under its own address, not dropped");
        assert!(parse_top_holders(&largest, &multi, 0.0).is_err());
    }


    // ---- slot watchdog and backfill

    #[test]
    fn the_slot_watchdog_fires_when_slot_updates_stop_and_not_before() {
        let mut w = SlotWatch::started(0);
        assert_eq!(w.check(10_000), None, "a fresh connection gets time for its first slot update");
        assert!(w.check(SLOT_FIRST_WAIT_MS + 1).unwrap().contains("after connecting"), "never any slot update: stalled");
        w.on_slot(20_000);
        w.on_slot(20_400);
        assert_eq!(w.check(20_400 + SLOT_STALL_MS), None, "exactly at the limit is still fine");
        let why = w.check(20_400 + SLOT_STALL_MS + 1).unwrap();
        assert!(why.contains("no update from the node for 6 s"), "{why}");
        w.on_slot(30_000);
        assert_eq!(w.check(30_100), None, "a new update clears it");
        assert_eq!(w.slots_seen, 3);
        // a node that refuses slotSubscribe turns the watchdog off instead of reconnecting forever
        let mut off = SlotWatch::started(0);
        off.disable();
        assert_eq!(off.check(1_000_000), None);
    }

    #[test]
    fn slot_messages_feed_the_watchdog_and_a_refused_slot_subscribe_is_not_a_trade_feed_error() {
        let store = TradeStore::default();
        let stats = FeedStats::default();
        let mut sess = FeedSession { next_id: 100, slots: SlotWatch::started(0), ..Default::default() };
        let want = HashMap::new();
        on_ws_text(r#"{"jsonrpc":"2.0","method":"slotNotification","params":{"result":{"slot":300000001,"parent":300000000,"root":299999969},"subscription":7}}"#, 5_000, &want, &store, &stats, &mut sess, &|_| {});
        assert_eq!(sess.slots.slots_seen, 1);
        assert_eq!(sess.slots.check(5_000 + SLOT_STALL_MS + 1).is_some(), true);
        on_ws_text(r#"{"jsonrpc":"2.0","result":7,"id":1}"#, 5_000, &want, &store, &stats, &mut sess, &|_| {});
        assert_eq!(stats.sub_acks.load(std::sync::atomic::Ordering::Relaxed), 0, "the slot subscription is not a coin subscription");
        let mut sess2 = FeedSession { next_id: 100, slots: SlotWatch::started(0), ..Default::default() };
        on_ws_text(r#"{"jsonrpc":"2.0","error":{"code":-32601,"message":"Method not found"},"id":1}"#, 5_000, &want, &store, &stats, &mut sess2, &|_| {});
        assert_eq!(sess2.slots.check(1_000_000), None, "refused: watchdog off");
        assert_eq!(stats.sub_errors.load(std::sync::atomic::Ordering::Relaxed), 0);
    }

    #[test]
    fn slot_updates_are_only_kept_while_nothing_else_arrives_and_a_dead_socket_is_still_caught_in_six_seconds() {
        let mut w = SlotWatch::started(0);
        w.on_subscribed(9);
        let mut t = 0;
        // trades keep coming: after 30 s the slot updates are dropped
        while t < SLOT_DROP_AFTER_MS {
            assert_eq!(w.action(t), None);
            t += 500;
            w.on_data(t);
        }
        assert_eq!(w.action(t), Some(SlotAction::Unsubscribe(9)));
        assert_eq!(w.action(t + 100), None);
        // the data stops: slot updates are asked for again well before the stall limit
        assert_eq!(w.action(t + SLOT_ASK_AFTER_MS), Some(SlotAction::Subscribe));
        assert_eq!(w.action(t + SLOT_ASK_AFTER_MS + 100), None, "asked once");
        assert!(SLOT_ASK_AFTER_MS + 2_000 < SLOT_STALL_MS, "one watchdog tick and a round trip still fit");
        assert_eq!(w.check(t + SLOT_STALL_MS), None);
        assert!(w.check(t + SLOT_STALL_MS + 1).is_some(), "a socket that delivers nothing is reopened after six seconds, as before");
        // a slot update is not trade data: it keeps the socket alive but does not drop the slot updates
        let mut q = SlotWatch::started(0);
        q.on_subscribed(1);
        for s in 0..200 {
            q.on_slot(s * 400);
            assert_eq!(q.action(s * 400), None);
        }
    }

    #[test]
    fn stream_bytes_are_counted_per_coin_and_the_slot_clock_apart() {
        let store = TradeStore::default();
        let stats = FeedStats::default();
        let mut sess = FeedSession { next_id: 100, ..Default::default() };
        let want = HashMap::new();
        stats.sub_confirmed("M", 42, 1);
        let held = r#"{"jsonrpc":"2.0","method":"logsNotification","params":{"result":{"value":{"err":null,"logs":["x"]}},"subscription":42}}"#;
        let stray = r#"{"jsonrpc":"2.0","method":"logsNotification","params":{"result":{"value":{"err":null,"logs":["x"]}},"subscription":43}}"#;
        let slot = r#"{"jsonrpc":"2.0","method":"slotNotification","params":{"result":{"slot":1},"subscription":1}}"#;
        let now = 1_800_000_000_000;
        for m in [held, held, stray, slot] {
            on_ws_text(m, now, &want, &store, &stats, &mut sess, &|_| {});
        }
        assert_eq!(stats.bytes_today(now, 5), (slot.len() as u64, stray.len() as u64, vec![("M".to_string(), 2 * held.len() as u64)]));
        assert_eq!(stats.bytes_today(now + 2 * 86_400_000, 5), (0, 0, vec![]), "a new day starts from nothing");
        for i in 0..1_000 {
            stats.add_bytes(&format!("c{i}"), 1, now);
        }
        assert!(stats.bytes_by.lock().unwrap().1.len() <= MAX_BYTE_OWNERS + 1);
        assert_eq!(stats.bytes_today(now, 1).2[0].0, "M", "the big ones are kept");
    }

    #[test]
    fn a_held_curve_notification_without_a_trade_marks_the_coin_dirty() {
        let store = TradeStore::default();
        let stats = FeedStats::default();
        let mut sess = FeedSession { next_id: 100, ..Default::default() };
        let mut want = HashMap::new();
        want.insert("M".to_string(), "C".to_string());
        sess.pending.insert(101, ("M".into(), Instant::now(), 0));
        on_ws_text(r#"{"jsonrpc":"2.0","result":42,"id":101}"#, 10, &want, &store, &stats, &mut sess, &|_| {});
        assert_eq!(stats.sub_state("M"), Some((10, 0)));
        let note = |err: &str, logs: &str| format!(r#"{{"jsonrpc":"2.0","method":"logsNotification","params":{{"result":{{"context":{{"slot":1}},"value":{{"signature":"s","err":{err},"logs":[{logs}]}}}},"subscription":42}}}}"#);
        on_ws_text(&note(r#"{"InstructionError":[0,"x"]}"#, r#""Program log: a""#), 20, &want, &store, &stats, &mut sess, &|_| {});
        assert_eq!(stats.sub_state("M"), Some((10, 0)), "a failed transaction changed nothing");
        on_ws_text(&note("null", r#""Program log: a","Log truncated""#), 30, &want, &store, &stats, &mut sess, &|_| {});
        assert_eq!(stats.sub_state("M"), Some((10, 30)), "no trade line: dropped unparsed, but the coin is marked");
        let broken = format!(r#""{TRADE_B64_PREFIX}notbase64""#);
        on_ws_text(&note("null", &broken), 40, &want, &store, &stats, &mut sess, &|_| {});
        assert_eq!(stats.sub_state("M"), Some((10, 40)), "a trade line that does not decode");
        stats.subs_reset();
        assert_eq!(stats.sub_state("M"), None, "a reconnect confirms nothing");
    }

    #[test]
    fn backfill_plan_skips_failed_and_known_signatures_and_obeys_the_cap() {
        let sigs: Vec<(String, u64, bool)> = (0..20).map(|i| (format!("sig{i}"), 100 + i as u64, i == 2)).collect();
        let known: HashSet<String> = ["sig0".to_string(), "sig1".to_string()].into_iter().collect();
        let plan = plan_backfill(&sigs, &known, 5);
        assert_eq!(plan, vec!["sig3", "sig4", "sig5", "sig6", "sig7"], "newest first, sig2 failed, sig0 and sig1 already stored");
        assert!(plan_backfill(&sigs, &known, 0).is_empty());
        assert!(BACKFILL_TOTAL >= BACKFILL_PER_COIN && BACKFILL_TOTAL <= 100, "a reconnect can never run away with the rate budget");
    }

    fn tx_json(sig: &str, err: Value, logs: Vec<String>) -> Value {
        json!({"slot": 300_000_005u64, "blockTime": 1_795_000_000i64, "transaction": {"signatures": [sig]}, "meta": {"err": err, "logMessages": logs}})
    }

    #[test]
    fn missed_trades_are_read_from_a_transaction_with_the_same_top_of_stack_rule_and_land_once_in_the_store() {
        let mint = bs58::encode([3u8; 32]).into_string();
        let user = bs58::encode([8u8; 32]).into_string();
        let real = crate::pump::tests::encode_trade_event(&mint, &user, true, 1.0, 10.0, 31.0, 1.0e9, 1.0);
        let fake = crate::pump::tests::encode_trade_event(&mint, &user, true, 99.0, 10.0, 31.0, 1.0e9, 99.0);
        let pump = crate::pump::PUMP_PROGRAM;
        let tx = tx_json("sigX", Value::Null, vec![
            "Program Router1111 invoke [1]".into(), format!("Program data: {fake}"), format!("Program {pump} invoke [2]"), format!("Program data: {real}"), format!("Program {pump} success"), "Program Router1111 success".into(),
        ]);
        let t = trades_from_transaction(&tx, 5).unwrap();
        assert_eq!(t.len(), 1);
        assert_eq!((t[0].slot, t[0].recv_ms, t[0].signature.as_str()), (300_000_005, 1_795_000_000_000, "sigX"));
        assert!((t[0].sol - 1.0).abs() < 1e-9);
        // a failed transaction and a missing one give nothing
        assert!(trades_from_transaction(&tx_json("f", json!({"InstructionError":[0,"x"]}), vec![format!("Program {pump} invoke [1]"), format!("Program data: {real}")]), 5).unwrap().is_empty());
        assert!(trades_from_transaction(&Value::Null, 5).is_err());
        // into the store: a live copy and the backfilled copy are one trade
        let store = TradeStore::default();
        store.start(&mint);
        store.add(t[0].clone());
        store.add(Trade { recv_ms: 9, ..t[0].clone() });
        assert_eq!(store.snapshot(&mint).len(), 1);
        assert!(store.known_signatures(&mint).contains("sigX"));
    }

    #[test]
    fn trades_accepted_by_the_store_are_recorded_once() {
        let dir = std::env::temp_dir().join(format!("ct-store-rec-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let rec = crate::recorder::Recorder::new(dir.clone(), crate::config::RecorderCfg::default());
        let store = TradeStore::default();
        store.set_recorder(rec.clone());
        let t = crate::pump::decode_trade_event(REAL_SELL_B64, 1, "sig1", 1_795_000_000_000).unwrap();
        store.add(t.clone()); // not watched: not recorded
        store.start(&t.mint);
        store.add(t.clone());
        store.add(t.clone()); // duplicate: not recorded twice
        assert_eq!(rec.flush(), 1);
        let back = crate::recorder::read_dir(&dir, "", "").unwrap();
        assert_eq!(back.trades[&t.mint], vec![t]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn logs_notification_decoding_skips_failed() {
        let v = json!({"method":"logsNotification","params":{"result":{"context":{"slot":9},"value":{"signature":"sg","err":null,"logs":["Program 6EF8rrecthR5Dkzon8Nwu78hRvfCKubJ14M5uBEwF6P invoke [1]","Program log: x", format!("Program data: {REAL_SELL_B64}"),"Program 6EF8rrecthR5Dkzon8Nwu78hRvfCKubJ14M5uBEwF6P success"]}}}});
        assert_eq!(trades_from_logs_notification(&v, 1).len(), 1);
        let failed = json!({"method":"logsNotification","params":{"result":{"context":{"slot":9},"value":{"signature":"sg","err":{"InstructionError":[0,"x"]},"logs":["Program 6EF8rrecthR5Dkzon8Nwu78hRvfCKubJ14M5uBEwF6P invoke [1]", format!("Program data: {REAL_SELL_B64}")]}}}});
        assert!(trades_from_logs_notification(&failed, 1).is_empty());
    }
}
