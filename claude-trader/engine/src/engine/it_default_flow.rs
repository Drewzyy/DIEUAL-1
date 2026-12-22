//! Integration test: a realistic synthetic launch stream through the REAL engine with the shipped `config.json` (paper mode, learning mode
//! on, "take every trade" on, Crypto market switch in the state of a fresh install or an upgrade), against a fake Solana node that speaks
//! the same JSON-RPC over a real socket. It asserts that at least the explorer lane and the momentum lane open paper positions.
//!
//! Only things that are timing, not rules, are changed from the shipped file: paper buys never fail by chance (so one run is not a coin
//! flip) and the paper fill delay is 0. The coins are given a launch time in the past instead of waiting out the 60 s watch.

use super::*;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, AtomicU8};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

/// What the fake node does with a call.
pub const NODE_OK: u8 = 0;
/// Every call answers HTTP 429 (a Helius key that ran out of credits).
pub const NODE_429: u8 = 1;

pub struct FakeNode {
    pub url: String,
    pub calls: Arc<std::sync::Mutex<HashMap<String, u64>>>,
    pub mode: Arc<AtomicU8>,
    pub total: Arc<AtomicU64>,
    /// curve address -> signature of the create transaction
    pub create_sigs: Arc<std::sync::Mutex<HashMap<String, String>>>,
}

impl FakeNode {
    pub async fn start() -> FakeNode {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        let node = FakeNode { url: format!("http://127.0.0.1:{port}"), calls: Default::default(), mode: Arc::new(AtomicU8::new(NODE_OK)), total: Arc::new(AtomicU64::new(0)), create_sigs: Default::default() };
        let (calls, mode, total, sigs, base) = (node.calls.clone(), node.mode.clone(), node.total.clone(), node.create_sigs.clone(), node.url.clone());
        tokio::spawn(async move {
            loop {
                let Ok((mut s, _)) = l.accept().await else { return };
                let (calls, mode, total, sigs, base) = (calls.clone(), mode.clone(), total.clone(), sigs.clone(), base.clone());
                tokio::spawn(async move {
                    let mut buf: Vec<u8> = vec![];
                    loop {
                        // one HTTP request: headers, then Content-Length bytes
                        let (head_end, clen) = loop {
                            if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                                let head = String::from_utf8_lossy(&buf[..p]).to_lowercase();
                                let clen = head.lines().find_map(|l| l.strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap_or(0))).unwrap_or(0);
                                break (p + 4, clen);
                            }
                            let mut tmp = [0u8; 4096];
                            match s.read(&mut tmp).await {
                                Ok(0) | Err(_) => return,
                                Ok(n) => buf.extend_from_slice(&tmp[..n]),
                            }
                        };
                        while buf.len() < head_end + clen {
                            let mut tmp = [0u8; 4096];
                            match s.read(&mut tmp).await {
                                Ok(0) | Err(_) => return,
                                Ok(n) => buf.extend_from_slice(&tmp[..n]),
                            }
                        }
                        let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
                        let body: Vec<u8> = buf[head_end..head_end + clen].to_vec();
                        buf.drain(..head_end + clen);
                        let (status, out) = if head.starts_with("GET ") {
                            (200, serde_json::json!({"name": "Test coin", "image": format!("{base}/img.png"), "twitter": "https://x.com/testcoin", "website": "https://example.com"}).to_string())
                        } else if mode.load(std::sync::atomic::Ordering::Relaxed) == NODE_429 {
                            total.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            (429, "{}".to_string())
                        } else {
                            let v: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
                            let method = v["method"].as_str().unwrap_or("").to_string();
                            *calls.lock().unwrap().entry(method.clone()).or_default() += 1;
                            total.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            let result = answer(&v, &sigs);
                            (200, serde_json::json!({"jsonrpc": "2.0", "id": 1, "result": result}).to_string())
                        };
                        let resp = format!("HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{out}", out.len());
                        if s.write_all(resp.as_bytes()).await.is_err() {
                            return;
                        }
                    }
                });
            }
        });
        node
    }
    pub fn count(&self, method: &str) -> u64 {
        self.calls.lock().unwrap().get(method).copied().unwrap_or(0)
    }
}

/// What a healthy mainnet node answers for the calls the entry path makes.
fn answer(v: &serde_json::Value, sigs: &std::sync::Mutex<HashMap<String, String>>) -> serde_json::Value {
    use base64::Engine;
    let p = &v["params"];
    match v["method"].as_str().unwrap_or("") {
        "getAccountInfo" => {
            if p[1]["encoding"] == "jsonParsed" {
                serde_json::json!({"context": {"slot": 1}, "value": {"data": {"program": "spl-token", "parsed": {"type": "mint", "info": {"decimals": 6, "supply": "1000000000000000", "mintAuthority": null, "freezeAuthority": null}}}}})
            } else {
                // a pump.fun bonding-curve account: 206 bytes, SOL quote, not mayhem, created at slot 299_999_999
                let mut d = vec![0u8; 206];
                d[8..16].copy_from_slice(&700_000_000_000_000u64.to_le_bytes());
                d[16..24].copy_from_slice(&40_000_000_000u64.to_le_bytes());
                d[32..40].copy_from_slice(&10_000_000_000u64.to_le_bytes());
                d[166..174].copy_from_slice(&299_999_999u64.to_le_bytes());
                serde_json::json!({"context": {"slot": 1}, "value": {"data": [base64::engine::general_purpose::STANDARD.encode(d), "base64"]}})
            }
        }
        "getSignaturesForAddress" => {
            let addr = p[0].as_str().unwrap_or("");
            match sigs.lock().unwrap().get(addr) {
                // the curve: only its creation transaction, in the first slot (a clean launch)
                Some(sig) => serde_json::json!([{"signature": sig, "slot": 300_000_000u64, "err": null, "blockTime": now_ms() / 1000}]),
                // a creator wallet: brand new and funded by nobody we know
                None => serde_json::json!([]),
            }
        }
        "getBalance" => serde_json::json!({"context": {"slot": 1}, "value": 5_000_000_000u64}),
        "getTokenLargestAccounts" => {
            let v: Vec<_> = (0..10).map(|i| serde_json::json!({"address": format!("TA{i}"), "amount": "10000000000000", "decimals": 6})).collect();
            serde_json::json!({"context": {"slot": 1}, "value": v})
        }
        "getMultipleAccounts" => {
            let n = p[0].as_array().map(|a| a.len()).unwrap_or(0);
            let v: Vec<_> = (0..n).map(|i| serde_json::json!({"data": {"parsed": {"info": {"owner": format!("HolderWallet{i:02}xxxxxxxxxxxxxxxxxxxxxxxxxxxxx")}}}})).collect();
            serde_json::json!({"context": {"slot": 1}, "value": v})
        }
        _ => serde_json::Value::Null,
    }
}

fn good_report() -> Vec<Result<Option<serde_json::Value>, String>> {
    let r = serde_json::json!({"rugged": false, "creator": "c", "token": {"supply": 1.0e15}, "topHolders": [{"owner": "w1", "pct": 2.0}], "risks": [], "fileMeta": {"image": "i"}});
    (0..40).map(|_| Ok(Some(r.clone()))).collect()
}

/// The engine context the app builds, from the shipped config.json, with a real `Rpc` pointed at the fake node. A fresh `Db` has no
/// `market.cryptoEnabled` key and no saved settings, like a first start; `kv_before` lets a test write keys an upgraded database holds.
pub async fn ctx_for(node: &FakeNode, kv_before: &[(&str, &str)]) -> Arc<Ctx> {
    ctx_and_rpc(node, kv_before).await.0
}

pub async fn ctx_and_rpc(node: &FakeNode, kv_before: &[(&str, &str)]) -> (Arc<Ctx>, Arc<Rpc>) {
    ctx_and_rpc_db(node, kv_before, Arc::new(Db::open(":memory:").unwrap())).await
}

pub async fn ctx_and_rpc_db(node: &FakeNode, kv_before: &[(&str, &str)], db: Arc<Db>) -> (Arc<Ctx>, Arc<Rpc>) {
    let mut cfg = Config::from_json(include_str!("../../../config.json")).unwrap();
    cfg.paper_fill.buy_fail_pct = 0.0;
    cfg.paper_fill.sell_fail_pct = 0.0;
    cfg.paper_fill.delay_ms_min = 0;
    cfg.paper_fill.delay_ms_max = 0;
    for (k, v) in kv_before {
        db.kv_set(k, v);
    }
    let hub = Hub::new();
    let rpc = Arc::new(Rpc::new(&node.url, 6.0));
    let dir = std::env::temp_dir().join(format!("ct-it-{}-{}", now_ms(), node.total.load(std::sync::atomic::Ordering::Relaxed)));
    let trader = Trader::new(cfg.clone(), db.clone(), hub.clone(), TradeFeed::offline(), Some(rpc.clone()), 150.0, dir, false);
    let rc = Arc::new(crate::shield::net::RugCheck::scripted(good_report(), vec![Duration::from_millis(5); 3]));
    let holder_checks = crate::holder_checks::HolderChecks::new(rpc.clone(), db.clone());
    let shield = Shield::with_rugcheck(cfg.clone(), db.clone(), rpc.clone(), ShieldOpts { relax_egress: false }, rc);
    let mon = Arc::new(MonitorState::default());
    mon.connected.store(true, Ordering::Relaxed);
    (Arc::new(Ctx { cfg: cfg.clone(), links: Default::default(), shield, holder_checks, xmon: crate::xmon::XMon::new(db.clone(), hub.clone(), cfg.x_monitor.clone()), trader, hub, db, mon, chain_slots: Semaphore::new(6), checking: AtomicU32::new(0), observing: AtomicU32::new(0), picked: AtomicU32::new(0), inflight_tokens: AtomicU32::new(0), dropped_tokens: AtomicU32::new(0), dropped_watch: AtomicU32::new(0), life: Default::default(), life_inflight: Default::default(), x_scores: Default::default(), thesis: Default::default() }), rpc)
}

/// A launch event for coin number `n` (a real create message with its own addresses).
pub fn launch(n: u32, node: &FakeNode) -> FeedMsg {
    let mut t = match crate::pump::parse_feed(crate::pump::tests::REAL_CREATE) {
        crate::pump::Parsed::Create(m) => m,
        _ => panic!(),
    };
    t.mint = format!("ItMint{n:03}1111111111111111111111111111111111");
    t.bonding_curve_key = format!("ItCurve{n:03}111111111111111111111111111111");
    t.trader_public_key = format!("ItCreator{n:03}1111111111111111111111111111");
    t.signature = format!("ItCreateSig{n:03}");
    let words = ["Zanzibar Otter", "Purple Lantern", "Quantum Biscuit", "Velvet Anvil", "Cosmic Pickle", "Neon Walrus"];
    let syms = ["ZOTR", "PLNT", "QBSC", "VANV", "CPKL", "NWLR"];
    t.name = words[n as usize % 6].to_string();
    t.symbol = syms[n as usize % 6].to_string();
    t.uri = format!("{}/meta/{n}.json", node.url);
    node.create_sigs.lock().unwrap().insert(t.bonding_curve_key.clone(), t.signature.clone());
    t
}

/// What a pump.fun coin that people are buying looks like on the feed: 20 different wallets buying over the first minute, a few small
/// sells, volume growing, the curve filling to about 9 SOL. Trades are put into the store as the WebSocket feed would, `age_secs` ago.
pub fn busy_stream(ctx: &Ctx, t: &FeedMsg, age_secs: i64) -> i64 {
    ctx.trader.feed.store.set_all(true);
    let t0 = now_ms() - age_secs * 1000;
    let mut sim = crate::replay::Sim::new(&t.mint);
    // buying speeds up: 8 buyers in the first half of the watch, 18 in the second
    for i in 0..26u32 {
        let at = if i < 8 { 8.0 + i as f64 * 3.5 } else { 40.0 + (i - 8) as f64 * 1.7 };
        let w = format!("Wallet{i:02}xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx");
        sim.trade(at, &w, true, 0.08 + (i as f64).powf(1.5) * 0.0045);
        if i % 9 == 8 {
            sim.trade(at + 0.8, &w, false, 0.05);
        }
    }
    // the coin stays alive afterwards (the explorer looks at it later)
    let mut x = 70.0;
    while x < age_secs as f64 - 5.0 {
        sim.trade(x, &format!("Late{:02}xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx", (x as u32) % 50), true, 0.08);
        x += 20.0;
    }
    sim.out.sort_by_key(|e| e.0);
    for (i, (o, tr)) in sim.out.iter().enumerate() {
        ctx.trader.feed.store.add(Trade { recv_ms: t0 + o, slot: 300_000_040 + (*o / 400) as u64 + i as u64, signature: format!("{}-s{i}", t.mint), ..tr.clone() });
    }
    t0
}

pub fn lane_positions(ctx: &Ctx, lane: &str) -> i64 {
    ctx.db.with_conn(|c| c.query_row("SELECT COUNT(*) FROM positions WHERE lane=?", [lane], |r| r.get(0)).unwrap())
}

/// Every block reason recorded for the coin, to read in a failure message.
pub fn why_not(ctx: &Ctx, mint: &str) -> Vec<String> {
    ctx.db.with_conn(|c| c.prepare("SELECT stage||' '||outcome||' '||reason||' '||detail FROM decisions WHERE mint=? ORDER BY ts, rowid").unwrap().query_map([mint], |r| r.get::<_, String>(0)).unwrap().flatten().collect())
}

async fn run_book(ctx: &Arc<Ctx>, mint: &str) {
    for _ in 0..30 {
        tokio::time::sleep(Duration::from_millis(20)).await;
        if !life_tick(ctx, mint, now_ms()).await {
            break;
        }
    }
}

/// Make the explorer's random moment (60 to 600 s after launch) due now, as it will be some minutes into a coin's life.
fn explorer_due_now(ctx: &Ctx, mint: &str) {
    if let Some(c) = ctx.life.lock().unwrap().get_mut(mint) {
        c.explore_at = 0;
    }
}

async fn flow_of_coins(ctx: &Arc<Ctx>, node: &FakeNode, n: u32) -> Vec<FeedMsg> {
    let mut coins = vec![];
    for i in 0..n {
        let t = launch(i, node);
        let t0 = busy_stream(ctx, &t, 75);
        process_token_at(ctx.clone(), t.clone(), t0).await;
        explorer_due_now(ctx, &t.mint);
        run_book(ctx, &t.mint).await;
        coins.push(t);
    }
    coins
}

#[tokio::test]
async fn a_fresh_install_with_the_shipped_config_opens_explorer_and_momentum_paper_positions_from_a_realistic_stream() {
    let node = FakeNode::start().await;
    let ctx = ctx_for(&node, &[]).await;
    assert!(ctx.trader.crypto_enabled(), "a fresh install has the Crypto market switch ON");
    assert!(ctx.trader.paper_unlimited() && ctx.trader.learner.cur.active(), "paper maxLearning and learning mode default on");
    let coins = flow_of_coins(&ctx, &node, 4).await;
    let (ex, mo) = (lane_positions(&ctx, "explorer"), lane_positions(&ctx, "momentum"));
    let why: Vec<String> = coins.iter().flat_map(|c| why_not(&ctx, &c.mint)).collect();
    assert!(ex >= 1, "the explorer opened no paper position. Decisions:\n{}", why.join("\n"));
    assert!(mo >= 1, "the momentum lane opened no paper position. Decisions:\n{}", why.join("\n"));
    // "Why no trades?" on the same database counts that hour and says it is working
    let now = crate::rpc::now_ms();
    let inputs = diagnostics_inputs(&ctx.trader, Some(ctx.as_ref()), &ctx.db, "https://mainnet.helius-rpc.com/?api-key=abcdef123456", now);
    let d = crate::diagnostics::build(&ctx.db, now, &inputs);
    let stage = |label: &str| d.stages.iter().find(|s| s.label == label).map(|s| s.count).unwrap_or(-1);
    assert!(stage("Coins seen") >= 4 && stage("Coins whose chain checks ran") >= 1, "{:?}", d.stages);
    assert!(d.fills >= 2 && d.lanes.iter().any(|l| l.lane == "explorer" && l.fills >= 1), "{:?} {:?}", d.fills, d.lanes);
    assert!(!crate::diagnostics::report_text(&d, &inputs).contains("abcdef123456"));
}

#[tokio::test]
async fn an_upgraded_install_with_old_saved_settings_still_trades() {
    // what a database that came from v0.1.85 and was upgraded can hold: the crypto switch written as "on", a saved feed mode and the old
    // learning settings blob
    let node = FakeNode::start().await;
    let ctx = ctx_for(&node, &[("market.cryptoEnabled", "on"), ("feed_mode", "curve")]).await;
    let coins = flow_of_coins(&ctx, &node, 3).await;
    let why: Vec<String> = coins.iter().flat_map(|c| why_not(&ctx, &c.mint)).collect();
    assert!(lane_positions(&ctx, "explorer") + lane_positions(&ctx, "momentum") >= 1, "no position. Decisions:\n{}", why.join("\n"));
}

/// What the open positions do all day: every managed position reads its curve every 2 seconds through the exit-priority path.
fn start_position_pollers(rpc: &Arc<Rpc>, n: usize) -> Vec<tokio::task::JoinHandle<()>> {
    (0..n)
        .map(|i| {
            let rpc = rpc.clone();
            tokio::spawn(async move {
                loop {
                    let _ = rpc.curve_state(&format!("PollCurve{i:02}1111111111111111111111111111111")).await;
                    tokio::time::sleep(Duration::from_secs(2)).await;
                }
            })
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn many_open_positions_polling_their_curves_never_starve_the_entry_lookups_of_new_coins() {
    // 40 open paper positions is the paper limit ("take every trade"): 20 exit reads a second asked of a node limited to 6 a second
    let node = FakeNode::start().await;
    let (ctx, rpc) = ctx_and_rpc(&node, &[]).await;
    let pollers = start_position_pollers(&rpc, 40);
    tokio::time::sleep(Duration::from_secs(4)).await; // the queue of exit reads has been building
    let coins = flow_of_coins(&ctx, &node, 3).await;
    for p in pollers {
        p.abort();
    }
    let why: Vec<String> = coins.iter().flat_map(|c| why_not(&ctx, &c.mint)).collect();
    assert!(lane_positions(&ctx, "explorer") >= 1, "the entry lookups were starved by the exit reads. Decisions:\n{}", why.join("\n"));
}

#[tokio::test]
async fn a_node_that_refuses_for_a_while_at_launch_does_not_ban_the_coin_for_good() {
    // Helius answers 429 when the credits are used up or the rate is too high. A coin whose mint could not be read at launch is
    // "undecided", not "unsafe": once the node answers again, a lane that wants the coin checks it again.
    let node = FakeNode::start().await;
    let ctx = ctx_for(&node, &[]).await;
    node.mode.store(NODE_429, std::sync::atomic::Ordering::Relaxed);
    let t = launch(0, &node);
    let t0 = busy_stream(&ctx, &t, 75);
    process_token_at(ctx.clone(), t.clone(), t0).await;
    assert_eq!(lane_positions(&ctx, "explorer"), 0, "nothing can be bought while the mint is unreadable");
    node.mode.store(NODE_OK, std::sync::atomic::Ordering::Relaxed);
    explorer_due_now(&ctx, &t.mint);
    run_book(&ctx, &t.mint).await;
    assert!(lane_positions(&ctx, "explorer") >= 1, "the coin stayed banned after the node recovered:\n{}", why_not(&ctx, &t.mint).join("\n"));
}

fn pick_for(t: &FeedMsg) -> Pick {
    Pick { mint: t.mint.clone(), symbol: t.symbol.clone(), creator: t.trader_public_key.clone(), curve_key: t.bonding_curve_key.clone(), score: 70.0, features: EntryFeatures { score: 70.0, buyers: 12, buys: 30, sells: 5, ratio: 6.0, curve_sol: 8.0, age_seconds: 60.0, mcap_sol: 40.0, picked_ms: now_ms(), ..Default::default() }, size_factor: 1.0 }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn open_positions_on_trading_coins_read_nothing_from_the_node_and_quiet_ones_only_now_and_then() {
    let node = FakeNode::start().await;
    let ctx = ctx_for(&node, &[]).await;
    let styles = ["momentum", "explorer", "breakout", "second-wave", "grad-confirm", "quick-scalp"];
    let mut coins = vec![];
    for k in 0..24u32 {
        let t = launch(k, &node);
        busy_stream(&ctx, &t, 75);
        let style = styles[k as usize % styles.len()];
        ctx.trader.try_enter(style, &pick_for(&t)).await.unwrap_or_else(|e| panic!("{style} could not enter: {e}"));
        coins.push(t);
    }
    assert!(ctx.trader.open_count() >= 24);
    // 23 coins keep trading (a trade every second, as a live curve does); the last one goes quiet
    let quiet = coins.pop().unwrap();
    let feeder = {
        let ctx = ctx.clone();
        let coins = coins.clone();
        tokio::spawn(async move {
            let mut i = 0u64;
            loop {
                for t in &coins {
                    i += 1;
                    ctx.trader.feed.store.add(Trade { mint: t.mint.clone(), user: format!("Live{i}"), is_buy: true, sol: 0.05, tokens: 1.0e6, slot: 400_000_000 + i, signature: format!("live-{i}"), recv_ms: now_ms(), v_sol: 70.0, v_tokens: 4.0e8, real_sol: 40.0, ..Default::default() });
                }
                tokio::time::sleep(Duration::from_millis(1000)).await;
            }
        })
    };
    tokio::time::sleep(Duration::from_secs(10)).await;
    feeder.abort();
    let reads = node.count("getAccountInfo");
    // the trading coins need no read; the quiet one is read at most once per gap (4 s for the explorer, 2 s for the others) and by one task
    // only, whatever the number of lanes: well under one read a second for 24 open positions (the old loop made 12 a second)
    assert!(reads <= 8, "24 open positions made {reads} curve reads in 10 s");
    let _ = quiet;
}

#[tokio::test]
async fn a_database_made_by_the_fresh_install_of_v0_1_85_and_upgraded_still_trades() {
    // the tables exactly as release v0.1.85 created them (dumped from that release), opened by this build: every migration and every
    // `CREATE TABLE IF NOT EXISTS` of the later releases runs on it, then the same stream as above is fed through
    let dir = std::env::temp_dir().join(format!("ct-upgrade-{}", now_ms()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("old.db");
    {
        let c = rusqlite::Connection::open(&path).unwrap();
        c.execute_batch(include_str!("../../tests/fixtures/db_v0_1_85_schema.sql")).unwrap();
        c.execute_batch("PRAGMA user_version=2").unwrap();
        // what an install of that age holds: it has traded before
        c.execute("INSERT INTO kv(k,v) VALUES('market.cryptoEnabled','on')", []).ok();
    }
    let db = Arc::new(Db::open(path.to_str().unwrap()).expect("the old database must open and migrate"));
    let node = FakeNode::start().await;
    let (ctx, _) = ctx_and_rpc_db(&node, &[], db).await;
    let coins = flow_of_coins(&ctx, &node, 3).await;
    let why: Vec<String> = coins.iter().flat_map(|c| why_not(&ctx, &c.mint)).collect();
    assert!(lane_positions(&ctx, "explorer") >= 1 && lane_positions(&ctx, "momentum") >= 1, "no positions on the upgraded database. Decisions:\n{}", why.join("\n"));
    // the learning rows the explorer writes landed in tables that exist on the upgraded database
    let n: i64 = ctx.db.with_conn(|c| c.query_row("SELECT COUNT(*) FROM lm_samples", [], |r| r.get(0)).unwrap());
    assert!(n >= 1);
}

#[tokio::test]
async fn coins_that_never_got_going_are_let_go_and_busy_ones_stay_watched() {
    let node = FakeNode::start().await;
    let ctx = ctx_for(&node, &[]).await;
    let busy = launch(1, &node);
    let t0 = busy_stream(&ctx, &busy, 200);
    life_register(&ctx, &busy, t0, ShieldVerdict::Unchecked, t0 + 1_800_000);
    for n in 2..5 {
        let quiet = launch(n, &node);
        life_register(&ctx, &quiet, now_ms() - 200_000, ShieldVerdict::Unchecked, now_ms() + 1_600_000);
    }
    let fresh = launch(5, &node);
    life_register(&ctx, &fresh, now_ms() - 10_000, ShieldVerdict::Unchecked, now_ms() + 1_790_000);
    watch_tick(&ctx, now_ms());
    let book = ctx.life.lock().unwrap();
    assert!(book.contains_key(&busy.mint) && book.contains_key(&fresh.mint), "a coin people buy and a brand new coin are kept");
    assert_eq!((book.len(), ctx.dropped_watch.load(Ordering::Relaxed)), (2, 3), "the three quiet coins are let go");
    assert!(chain_check_min_trades(crate::credits::Level::Normal) < chain_check_min_trades(crate::credits::Level::Saving));
}
