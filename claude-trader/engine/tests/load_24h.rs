//! Synthetic 24 hour load test of the parts of the engine that hold data: the trade store, the event hub, the database and the learning
//! mode model. Time is simulated (the stores take the clock as an argument), so 24 hours of a busy pump.fun feed run in seconds.
//! The assertions are about BOUNDS: the stored trades, the coins, the hub history and the database rows must stop growing.
//!
//! `cargo test --release --test load_24h load_24h_rss -- --ignored --nocapture` runs the same feed alone in one process and prints the
//! real resident memory (a test binary that runs other tests in parallel cannot measure that).

use engine::curve::Rng;
use engine::db::{Db, DecisionRow};
use engine::events::{AgentId, EngineEvent};
use engine::hub::Hub;
use engine::pump::Trade;
use engine::rpc::TradeStore;
use std::sync::Arc;

const MIN: i64 = 60_000;
const T0: i64 = 1_800_000_000_000;

struct FeedStats {
    peak_trades: usize,
    peak_coins: usize,
    /// total stored trades sampled once an hour
    hourly: Vec<usize>,
    trades_fed: u64,
}

fn trade(mint: &str, i: u64, ms: i64, rng: &mut Rng) -> Trade {
    let buy = rng.f64() < 0.62;
    let v_sol = 30.0 + (i as f64).min(400.0) * 0.1;
    Trade { mint: mint.into(), user: format!("W{:08}", rng.next_u64() % 200_000), is_buy: buy, sol: 0.05 + rng.f64() * 1.5, tokens: 1.0e6, slot: (ms / 400) as u64, signature: format!("sig{}-{i}", mint), recv_ms: ms, v_sol, v_tokens: 1.0e9 / v_sol, real_sol: (v_sol - 30.0).max(0.0), ..Default::default() }
}

/// A day of launches at 30 a minute. Most coins die in a few trades; a few run for minutes; the odd one is huge.
fn run_feed(hours: i64, store: &TradeStore) -> FeedStats {
    store.set_all(true);
    let mut rng = Rng::new(42);
    let mut live: Vec<(String, i64, f64, u64)> = vec![]; // mint, ends at minute, trades per minute, trades so far
    let mut st = FeedStats { peak_trades: 0, peak_coins: 0, hourly: vec![], trades_fed: 0 };
    let mut serial = 0u64;
    for m in 0..hours * 60 {
        let base = T0 + m * MIN;
        for _ in 0..30 {
            serial += 1;
            let r = rng.f64();
            let (life, rate) = if r < 0.70 { (2 + (rng.next_u64() % 4) as i64, 1.0) } else if r < 0.95 { (4 + (rng.next_u64() % 12) as i64, 6.0) } else if r < 0.999 { (10 + (rng.next_u64() % 20) as i64, 30.0) } else { (40, 150.0) };
            live.push((format!("Mint{serial:07}"), m + life, rate, 0));
        }
        for c in live.iter_mut() {
            let n = (c.2 * (0.5 + rng.f64())) as u64;
            for _ in 0..n {
                c.3 += 1;
                let ms = base + (rng.next_u64() % MIN as u64) as i64;
                store.add(trade(&c.0, c.3, ms, &mut rng));
                st.trades_fed += 1;
            }
        }
        live.retain(|c| c.1 > m);
        for s in 0..6 {
            let now = base + s * 10_000;
            store.evict_collect(now);
            st.peak_trades = st.peak_trades.max(store.total_trades());
            st.peak_coins = st.peak_coins.max(store.active());
        }
        if m % 60 == 59 {
            st.hourly.push(store.total_trades());
        }
    }
    st
}

fn avg(v: &[usize]) -> f64 {
    v.iter().sum::<usize>() as f64 / v.len().max(1) as f64
}

#[test]
fn the_trade_store_stops_growing_over_a_simulated_24_hours_of_a_busy_feed() {
    let store = TradeStore::default();
    let st = run_feed(24, &store);
    assert!(st.trades_fed > 300_000, "the feed was busy: {}", st.trades_fed);
    // hard bounds (a little slack: the store is trimmed every 10 s, trades keep arriving in between)
    assert!(st.peak_trades <= engine::lifecycle::MAX_TOTAL_TRADES + 25_000, "peak stored trades {}", st.peak_trades);
    assert!(st.peak_coins <= engine::lifecycle::MAX_COINS + 600, "peak coins {}", st.peak_coins);
    // steady state: the second half of the day is not bigger than the first half after warm-up
    let early = avg(&st.hourly[4..12]);
    let late = avg(&st.hourly[12..24]);
    assert!(late <= early * 1.25 + 2000.0, "stored trades grew: {early:.0} -> {late:.0}");
    // a rough size: about 350 bytes a stored trade (strings, the dedup hash, the price point)
    let mb = st.peak_trades as f64 * 350.0 / 1_048_576.0;
    println!("trade store: peak {} trades ({mb:.0} MB estimated), {} coins, {} trades fed in 24 h", st.peak_trades, st.peak_coins, st.trades_fed);
    assert!(mb < 150.0, "estimated {mb:.0} MB");
}

#[test]
fn the_total_trade_budget_trims_the_store_even_when_every_coin_is_alive() {
    let store = TradeStore::default();
    store.set_all(true);
    let mut rng = Rng::new(9);
    for c in 0..3000 {
        for i in 0..150u64 {
            store.add(trade(&format!("Live{c:05}"), i, T0 + c as i64 * 5 + i as i64, &mut rng));
        }
    }
    assert!(store.total_trades() > engine::lifecycle::MAX_TOTAL_TRADES);
    store.evict_collect(T0 + 60_000);
    assert!(store.total_trades() <= engine::lifecycle::MAX_TOTAL_TRADES, "{}", store.total_trades());
    // and the coins that stayed are the ones that traded most recently
    assert!(store.last("Live02999").is_some());
}

#[test]
fn the_hub_keeps_a_bounded_history_and_sends_the_screen_far_fewer_events_than_it_is_given() {
    let hub = Hub::new();
    let mut rx = hub.subscribe();
    for i in 0..300_000i64 {
        match i % 5 {
            0 => hub.emit(EngineEvent::Activity { ts: i, agent: AgentId::Executor, text: format!("event {i}"), mint: None, source_url: None }),
            1 => hub.emit(EngineEvent::Pulse { from: AgentId::ScamShield, to: AgentId::TokenPicker, text: "x".into() }),
            2 => hub.emit(EngineEvent::Token { ts: i, mint: format!("M{i}"), symbol: "S".into(), name: "N".into(), creator: "C".into(), mcap_sol: 30.0 }),
            3 => hub.emit(EngineEvent::FeedHealth(engine::events::FeedHealthView { ts: i, ..Default::default() })),
            _ => hub.emit(EngineEvent::Links { mint: format!("M{i}"), website: String::new(), twitter: String::new(), telegram: String::new() }),
        }
        // the UI end drains, as the app does
        while rx.try_recv().is_ok() {}
    }
    let snap = hub.snapshot();
    assert!(snap.len() <= 1500 + 700, "history {}", snap.len());
    let (emitted, sent) = hub.counts();
    assert_eq!(emitted, 300_000);
    assert!(sent < emitted, "pulses and repeated state events are held back: {sent} of {emitted}");
}

#[test]
fn the_database_stops_growing_when_old_rows_are_pruned_every_day() {
    let db = Arc::new(Db::open(":memory:").unwrap());
    let mut sizes = vec![];
    let retention = 7u32;
    for day in 0..21i64 {
        let t = T0 + day * 86_400_000;
        db.with_conn(|c| {
            let tx = c.unchecked_transaction().unwrap();
            for i in 0..5000i64 {
                let _ = tx.execute("INSERT INTO decisions(ts,mint,symbol,stage,outcome,reason,detail,verdict) VALUES(?,?,?,?,?,?,?,?)", rusqlite::params![t + i * 17_000, format!("M{day}-{i}"), "S", "chain", "pass", "", "detail text of a decision row", ""]);
                let _ = tx.execute("INSERT INTO tokens_seen(mint,ts,name,symbol,creator,mcap_sol) VALUES(?,?,?,?,?,?)", rusqlite::params![format!("T{day}-{i}"), t + i * 17_000, "name", "SYM", "creator", 30.0]);
            }
            tx.commit().unwrap();
        });
        db.housekeeping(t + 86_400_000, retention, "explorer");
        let n: i64 = db.with_conn(|c| c.query_row("SELECT COUNT(*) FROM decisions", [], |r| r.get(0)).unwrap());
        sizes.push(n);
    }
    let cap = 5000 * (retention as i64 + 1);
    assert!(sizes.iter().all(|n| *n <= cap), "decisions never above {cap}: {sizes:?}");
    assert!(sizes[20] <= sizes[10] + 100, "no growth after warm-up: {sizes:?}");
    // a decision row the pruning must keep: the newest day
    let newest: i64 = db.with_conn(|c| c.query_row("SELECT COUNT(*) FROM decisions WHERE ts >= ?", [T0 + 20 * 86_400_000], |r| r.get(0)).unwrap());
    assert_eq!(newest, 5000);
    let _ = DecisionRow { ts: 0, mint: String::new(), symbol: String::new(), stage: String::new(), outcome: String::new(), reason: String::new(), detail: String::new(), verdict: String::new() };
}

#[test]
fn the_learning_mode_model_and_its_stored_rows_stay_small_over_two_simulated_weeks() {
    let cfg = engine::Config::from_json(include_str!("../../config.json")).unwrap();
    let db = Arc::new(Db::open(":memory:").unwrap());
    engine::learning::init(&db);
    let cur = Arc::new(engine::curriculum::Curriculum::new(db.clone(), &cfg));
    let mut rng = Rng::new(7);
    let per_day = 288;
    let mut id = 0i64;
    for day in 0..14i64 {
        for k in 0..per_day {
            id += 1;
            let ts = T0 + day * 86_400_000 + k * 300_000;
            let mut x = [0f32; engine::curriculum::NF];
            for v in x.iter_mut() {
                *v = (rng.f64() * 10.0) as f32;
            }
            cur.record_entry(id, "explorer", ts, "normal", &x);
            let win = (x[1] as f64) / 10.0 > rng.f64();
            let mut p = engine::position::Position::new_buying("explorer", &format!("M{id}"), "S", "C", "CV", 0.1, ts, 150.0);
            p.id = id;
            p.kind = "trade".into();
            p.exit_ms = Some(ts + 120_000);
            p.pnl_sol = if win { 0.03 } else { -0.025 };
            cur.on_close(&p);
        }
        cur.prune(T0 + (day + 1) * 86_400_000);
    }
    let rows: i64 = db.with_conn(|c| c.query_row("SELECT COUNT(*) FROM lm_samples", [], |r| r.get(0)).unwrap());
    assert!(rows <= cfg.learning_mode.retention_days as i64 * per_day + 400, "stored feature rows are bounded by the retention: {rows}");
    assert!(rows <= cfg.learning_mode.max_sample_rows as i64);
    let blob = db.kv_get("lm.model").unwrap();
    assert!(blob.len() < 40_000, "the model is kilobytes: {}", blob.len());
    // wait for any background refit to finish, then the model has seen every trade
    std::thread::sleep(std::time::Duration::from_millis(1500));
    assert!(cur.view(T0 + 15 * 86_400_000).model_n as i64 >= id - 5);
}

/// Real resident memory for the 24 hour feed. Run alone: `cargo test --release --test load_24h load_24h_rss -- --ignored --nocapture`.
#[test]
#[ignore]
fn load_24h_rss() {
    let before = engine::resource::rss_bytes().unwrap_or(0) as f64 / 1_048_576.0;
    let store = TradeStore::default();
    let st = run_feed(24, &store);
    let after = engine::resource::rss_bytes().unwrap_or(0) as f64 / 1_048_576.0;
    println!("RSS before {before:.0} MB, after the 24 h feed {after:.0} MB (peak {} stored trades, {} coins, {} trades fed)", st.peak_trades, st.peak_coins, st.trades_fed);
    assert!(after < 300.0, "{after:.0} MB");
}
