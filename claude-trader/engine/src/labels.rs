//! Standard outcomes for learning (paper only). The learning model is taught by ONE exit for every coin: take all of it at +50%, stop at
//! -30%, leave after 5 minutes (the random-entry control's exit), so results of lanes with different exits are never mixed. Every
//! entry gets this label, and so does a random sample of the coins the main lane turned away, so the model also sees what it
//! missed. A label never leads to a trade: it is a replay of the coin's own trade events with paper fills.
//!
//! Helius budget: holding a coin's feed can cost stream bytes. A day has a fixed share of the budget for it. A label reserves its
//! worst case before it starts and is cut off (censored) when it passes that, so the share cannot be passed. At the end only the
//! bytes that nobody else was already paying for are kept. In program-wide mode every trade is streamed anyway, so it costs nothing.

use crate::config::Config;
use crate::pump::{FeedMsg, Trade};
use crate::rpc::now_ms;
use crate::trader::Trader;
use rusqlite::params;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// Share of the daily Helius budget that labels may use.
pub const BUDGET_SHARE: f64 = 0.08;
/// Rejected coins stop being sampled at this part of the share: the rest is kept for the coins that were entered.
pub const REJECT_PART: f64 = 0.5;
/// Share of the rejected coins that are picked for a label, chosen from the coin's address.
pub const REJECT_SAMPLE: f64 = 0.25;
pub const MAX_CONCURRENT: u32 = 40;
/// Most labels started in a day, whatever they cost.
pub const MAX_PER_DAY: u32 = 2_000;
/// A label that sees more trades than this is cut off.
pub const MAX_TRADES: u64 = 400;
/// Generous size of one trade on the stream.
pub const BYTES_PER_TRADE: f64 = 4_000.0;
const SPEND_KEY: &str = "labels.spend";
const FEED_GAP: &str = "feed gap";

fn credits_for(trades: u64) -> f64 {
    trades as f64 * BYTES_PER_TRADE / 1e6 * crate::credits::CREDITS_PER_MB
}

/// What the label is made from.
#[derive(Debug, Clone)]
pub struct Coin {
    pub mint: String,
    pub symbol: String,
    pub creator: String,
    pub curve: String,
}

pub struct Job {
    pub coin: Coin,
    /// The row of `lm_samples` this labels.
    pub sample_id: i64,
    pub decided_ms: i64,
    reserved: f64,
    day: i64,
    last_count: u64,
    seen: u64,
    paid: u64,
}

#[derive(Default)]
struct State {
    day: i64,
    /// Credits used or reserved today.
    spent: f64,
    started: u32,
    active: HashMap<String, u32>,
    loaded: bool,
}

#[derive(Default)]
pub struct Labeller {
    st: Mutex<State>,
}

pub fn init(db: &crate::db::Db) {
    db.with_conn(|c| {
        let _ = c.execute_batch("CREATE TABLE IF NOT EXISTS labels(id INTEGER PRIMARY KEY AUTOINCREMENT, ts INTEGER NOT NULL, mint TEXT NOT NULL, rejected TEXT, outcome TEXT, ret REAL, censored TEXT);");
    });
}

fn delay_ms(cfg: &Config) -> i64 {
    ((cfg.paper_fill.delay_ms_min + cfg.paper_fill.delay_ms_max) / 2) as i64
}

/// When the standard exit must be over for an entry decided at `decided_ms`.
pub fn end_ms(cfg: &Config, decided_ms: i64) -> i64 {
    decided_ms + 2 * delay_ms(cfg) + crate::config::STANDARD_HOLD_SECS as i64 * 1000 + 2_000
}

/// The standard outcome of buying at `decided_ms` (filled one paper delay later): (why it closed, net return, when). None when the
/// buy could not be priced or would have been refused.
pub fn judge(cfg: &Config, coin: &Coin, trades: &[Trade], decided_ms: i64) -> Option<(String, f64, i64)> {
    let msg = FeedMsg { mint: coin.mint.clone(), symbol: coin.symbol.clone(), trader_public_key: coin.creator.clone(), bonding_curve_key: coin.curve.clone(), ..Default::default() };
    crate::backtest::standard_trade(cfg, &msg, trades, decided_ms, delay_ms(cfg)).map(|t| (t.reason, t.ret, t.exit_ms))
}

impl Trader {
    /// Start a label. `rejected` is why the coin was turned away (None for an entry). False when learning is off or the day's
    /// share of the budget has no room for it.
    /// One label per coin at a time: lanes that entered the same coin would give the model near-identical rows.
    pub fn label_start(self: &Arc<Self>, coin: Coin, sample_id: i64, rejected: bool, decided_ms: i64) -> Option<Job> {
        if !self.learner.cur.active() || self.credit_level() != crate::credits::Level::Normal {
            return None;
        }
        let now = now_ms();
        let day = crate::timefmt::local_day_start(now);
        let reserve = if self.feed.all_trades() { 0.0 } else { credits_for(MAX_TRADES) };
        let budget = self.rpc.as_ref().map(|r| r.meter.budget()).unwrap_or(crate::credits::DEFAULT_DAILY_BUDGET);
        let cap = budget * BUDGET_SHARE * if rejected { REJECT_PART } else { 1.0 };
        {
            let mut g = self.labeller.st.lock().unwrap();
            if !g.loaded {
                g.loaded = true;
                if let Some(v) = self.db.kv_get(SPEND_KEY).and_then(|s| serde_json::from_str::<(i64, f64, u32)>(&s).ok()) {
                    (g.day, g.spent, g.started) = v;
                }
            }
            if g.day != day {
                (g.day, g.spent, g.started) = (day, 0.0, 0);
            }
            if g.active.contains_key(&coin.mint) || g.active.values().sum::<u32>() >= MAX_CONCURRENT || g.started >= MAX_PER_DAY || g.spent + reserve > cap + 1e-9 {
                return None;
            }
            g.spent += reserve;
            g.started += 1;
            *g.active.entry(coin.mint.clone()).or_default() += 1;
            self.db.kv_set(SPEND_KEY, &serde_json::to_string(&(g.day, g.spent, g.started)).unwrap_or_default());
        }
        self.hold_feed(&coin.mint, &coin.curve);
        let last_count = self.feed.store.life_light(&coin.mint, now).map(|l| l.trades as u64).unwrap_or(0);
        Some(Job { coin, sample_id, decided_ms, reserved: reserve, day, last_count, seen: 0, paid: 0 })
    }

    /// One look at a running label. None = keep watching, Some(Ok) = the window is over, Some(Err) = the data cannot be trusted.
    pub fn label_tick(&self, job: &mut Job, now: i64) -> Option<Result<(), &'static str>> {
        let life = self.feed.store.life_light(&job.coin.mint, now);
        let count = life.as_ref().map(|l| l.trades as u64).unwrap_or(job.last_count);
        let new = count.saturating_sub(job.last_count);
        job.last_count = count;
        job.seen += new;
        let mine = self.labeller.st.lock().unwrap().active.get(&job.coin.mint).copied().unwrap_or(0);
        let holders = self.feed_refs.lock().unwrap().get(&job.coin.mint).copied().unwrap_or(0);
        if holders <= mine {
            job.paid += new; // nobody but the labels wants this coin: these bytes are ours
        }
        if job.reserved > 0.0 && job.seen > MAX_TRADES {
            return Some(Err("too many trades for the budget"));
        }
        if self.credit_level() == crate::credits::Level::Minimum {
            return Some(Err("budget spent"));
        }
        if life.map(|l| l.graduated).unwrap_or(false) {
            return Some(Err("the coin left the curve"));
        }
        let since = self.feed.connected_since_ms.load(std::sync::atomic::Ordering::Relaxed);
        if !self.feed.connected.load(std::sync::atomic::Ordering::Relaxed) || since > job.decided_ms {
            return Some(Err(FEED_GAP));
        }
        (now >= end_ms(&self.cfg, job.decided_ms)).then_some(Ok(()))
    }

    /// Judge and store a label, teach the model, give the feed back and settle the budget.
    pub fn label_finish(self: &Arc<Self>, job: Job, ended: Result<(), &'static str>, now: i64) {
        let judged = || judge(&self.cfg, &job.coin, &self.feed.store.snapshot(&job.coin.mint), job.decided_ms);
        // A cut-off (graduated, too many trades, budget) must not decide which coins get a label, or the fast winners go missing: an
        // exit that had already happened still counts. After a feed gap nothing does.
        let result = match ended {
            Ok(()) => judged().ok_or("no fill"),
            Err(why) if why != FEED_GAP => judged().filter(|j| j.2 <= now).ok_or(why),
            Err(why) => Err(why),
        };
        self.release_feed(&job.coin.mint);
        {
            let mut g = self.labeller.st.lock().unwrap();
            if let Some(n) = g.active.get_mut(&job.coin.mint) {
                *n -= 1;
                if *n == 0 {
                    g.active.remove(&job.coin.mint);
                }
            }
            if g.day == job.day && job.reserved > 0.0 {
                g.spent -= job.reserved - credits_for(job.paid).min(job.reserved);
                self.db.kv_set(SPEND_KEY, &serde_json::to_string(&(g.day, g.spent, g.started)).unwrap_or_default());
            }
        }
        let (outcome, ret, censored) = match &result {
            Ok((why, ret, _)) => (Some(why.clone()), Some(*ret), None),
            Err(why) => (None, None, Some(*why)),
        };
        let mint = job.coin.mint.clone();
        self.db.with_conn(|c| {
            // a rejected coin's row is made when the label starts; an entry's is made here
            let id = -job.sample_id;
            if job.sample_id < 0 {
                let _ = c.execute("UPDATE labels SET outcome=?, ret=?, censored=? WHERE id=?", params![outcome, ret, censored, id]);
            } else {
                let _ = c.execute("INSERT INTO labels(ts,mint,outcome,ret,censored) VALUES(?,?,?,?,?)", params![job.decided_ms, mint, outcome, ret, censored]);
            }
        });
        match result {
            Ok((_, ret, _)) => {
                self.learner.cur.on_label(job.sample_id, ret, now);
            }
            Err(_) => self.learner.cur.drop_sample(job.sample_id),
        }
    }

    /// Label an entry in the background. Without room for it, its sample is dropped.
    pub fn label(self: &Arc<Self>, coin: Coin, sample_id: i64, decided_ms: i64) {
        match self.label_start(coin, sample_id, false, decided_ms) {
            Some(job) => self.label_watch(job),
            None => self.learner.cur.drop_sample(sample_id),
        }
    }

    fn label_watch(self: &Arc<Self>, mut job: Job) {
        if tokio::runtime::Handle::try_current().is_err() {
            return;
        }
        let me = self.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                let now = now_ms();
                if let Some(ended) = me.label_tick(&mut job, now) {
                    // the replay is real work: off the runtime the exit loops share
                    let _ = tokio::task::spawn_blocking(move || me.label_finish(job, ended, now)).await;
                    return;
                }
            }
        });
    }

    /// A coin the main lane turned away: label a sample of them so the model also learns from what was missed. Never buys anything.
    pub fn label_rejected(self: &Arc<Self>, coin: Coin, reason: &str, x: &[f32; crate::curriculum::NF]) {
        if !self.learner.cur.active() || crate::strategies::mint_draws(&format!("label:{}", coin.mint)).0 >= REJECT_SAMPLE {
            return;
        }
        let now = now_ms();
        let id = self.db.with_conn(|c| {
            let _ = c.execute("INSERT INTO labels(ts,mint,rejected) VALUES(?,?,?)", params![now, coin.mint, reason]);
            c.last_insert_rowid()
        });
        match self.label_start(coin, -id, true, now) {
            Some(job) => {
                self.learner.cur.record_entry(-id, "rejected", now, self.market_mode().name(), x);
                self.label_watch(job);
            }
            None => self.db.with_conn(|c| {
                let _ = c.execute("DELETE FROM labels WHERE id=?", params![id]);
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Db;
    use crate::hub::Hub;
    use crate::rpc::TradeFeed;

    fn cfg() -> Config {
        let mut c = Config::from_json(include_str!("../../config.json")).unwrap();
        c.mode = crate::config::Mode::Paper;
        c.learning_mode.enabled = true;
        c.paper_fill.delay_ms_min = 0;
        c.paper_fill.delay_ms_max = 0;
        c
    }

    fn mk(c: Config) -> (Arc<Trader>, Arc<Db>) {
        let db = Arc::new(Db::open(":memory:").unwrap());
        let dir = std::env::temp_dir().join(format!("ct-labels-{}", now_ms()));
        (Trader::new(c, db.clone(), Hub::new(), TradeFeed::offline(), None, 150.0, dir, true), db)
    }

    fn coin(mint: &str) -> Coin {
        Coin { mint: mint.into(), symbol: "S".into(), creator: "dev".into(), curve: "C".into() }
    }

    /// A trade at `ms` that leaves the curve `v_sol` deep.
    fn trade(mint: &str, ms: i64, v_sol: f64, n: u64) -> Trade {
        Trade { mint: mint.into(), user: format!("u{n}"), is_buy: true, sol: 0.5, tokens: 1.0e6, slot: n, signature: format!("s{n}"), recv_ms: ms, v_sol, v_tokens: 1.0e9 * 32.0 / v_sol, real_sol: v_sol - 30.0, ..Default::default() }
    }

    #[test]
    fn the_standard_exit_labels_take_profit_stop_and_time() {
        let c = cfg();
        let at = 1_000_000;
        let run = |after: f64| {
            let t = [trade("m", at - 1000, 32.0, 1), trade("m", at + 20_000, after, 2), trade("m", at + 400_000, after, 3)];
            judge(&c, &coin("m"), &t, at).unwrap()
        };
        // the price goes with the square of v_sol
        let (why, ret, _) = run(45.0);
        assert!(ret > 0.5, "{why} {ret}");
        let (why2, ret2, _) = run(25.0);
        assert!(ret2 < -0.3 && why2 != why, "{why2} {ret2}");
        let (why3, ret3, _) = run(32.0);
        assert!(ret3 < 0.0 && ret3 > -0.1 && why3 != why && why3 != why2, "{why3} {ret3}");
    }

    #[test]
    fn a_label_teaches_the_model_frees_the_feed_and_never_buys() {
        let (t, db) = mk(cfg());
        let x = [1.0f32; crate::curriculum::NF];
        let mint = (0..).map(|i| format!("m{i}")).find(|m| crate::strategies::mint_draws(&format!("label:{m}")).0 < REJECT_SAMPLE).unwrap();
        t.label_rejected(coin(&mint), "score below 60", &x);
        let id: i64 = db.with_conn(|c| c.query_row("SELECT id FROM labels WHERE rejected='score below 60'", [], |r| r.get(0)).unwrap());
        // outside a runtime nothing is watched: drop that job and run the same steps by hand
        t.labeller.st.lock().unwrap().active.clear();
        let mut job = t.label_start(coin(&mint), -id, true, now_ms()).unwrap();
        t.learner.cur.record_entry(-id, "rejected", job.decided_ms, "normal", &x);
        let at = job.decided_ms;
        t.feed.store.add(trade(&mint, at - 10, 32.0, 1));
        t.feed.store.add(trade(&mint, at + 5_000, 45.0, 2));
        assert_eq!(t.label_tick(&mut job, at + 6_000), None);
        let now = end_ms(&t.cfg, at);
        let ended = t.label_tick(&mut job, now).unwrap();
        t.label_finish(job, ended, now);
        let (y, censored): (i64, Option<String>) = db.with_conn(|c| c.query_row("SELECT y, (SELECT censored FROM labels WHERE id=?1) FROM lm_samples WHERE position_id=-?1", [id], |r| Ok((r.get(0)?, r.get(1)?))).unwrap());
        assert_eq!((y, censored), (1, None));
        let positions: i64 = db.with_conn(|c| c.query_row("SELECT COUNT(*) FROM positions", [], |r| r.get(0)).unwrap());
        assert_eq!(positions, 0, "a label never trades");
    }

    #[test]
    fn labels_cannot_pass_their_share_of_the_budget() {
        let (t, db) = mk(cfg());
        let cap = crate::credits::DEFAULT_DAILY_BUDGET * BUDGET_SHARE;
        let one = credits_for(MAX_TRADES);
        let mut jobs = vec![];
        for i in 0..200 {
            match t.label_start(coin(&format!("a{i}")), i + 1, false, now_ms()) {
                Some(j) => jobs.push(j),
                None => break,
            }
        }
        assert_eq!(jobs.len(), ((cap / one) as usize).min(MAX_CONCURRENT as usize));
        assert!(jobs.len() as f64 * one <= cap);
        // rejected coins stop at their part, so entries keep the rest
        let reject_room = (cap * REJECT_PART / one) as usize;
        assert!(jobs.len() > reject_room && t.label_start(coin("r"), -1, true, now_ms()).is_none());
        // a coin that trades too much is cut off and its sample dropped
        let mut job = jobs.pop().unwrap();
        t.learner.cur.record_entry(job.sample_id, "momentum", 1, "normal", &[0.0; crate::curriculum::NF]);
        for n in 0..=MAX_TRADES {
            t.feed.store.add(trade(&job.coin.mint, job.decided_ms, 32.0, n + 1));
        }
        let at = job.decided_ms + 1000;
        let ended = t.label_tick(&mut job, at).unwrap();
        assert!(ended.is_err());
        let sample = job.sample_id;
        t.label_finish(job, ended, now_ms());
        let left: i64 = db.with_conn(|c| c.query_row("SELECT COUNT(*) FROM lm_samples WHERE position_id=?", [sample], |r| r.get(0)).unwrap());
        assert_eq!(left, 0);
        // the day's spend survives a restart
        let saved: (i64, f64, u32) = serde_json::from_str(&db.kv_get(SPEND_KEY).unwrap()).unwrap();
        assert!(saved.1 > 0.0 && saved.1 <= cap);
    }

    #[test]
    fn an_exit_that_happened_before_a_cut_off_still_counts() {
        let (t, db) = mk(cfg());
        let run = |id: i64, after: f64, cut: &'static str| {
            let m = format!("g{id}");
            let mut job = t.label_start(coin(&m), id, false, now_ms()).unwrap();
            assert!(t.label_start(coin(&m), id + 100, false, now_ms()).is_none(), "one label per coin");
            let at = job.decided_ms;
            t.learner.cur.record_entry(id, "momentum", at, "normal", &[0.0; crate::curriculum::NF]);
            t.feed.store.add(trade(&m, at - 10, 32.0, 1));
            t.feed.store.add(trade(&m, at + 5_000, after, 2));
            t.label_tick(&mut job, at + 6_000);
            t.label_finish(job, Err(cut), at + 20_000);
            db.with_conn(|c| c.query_row("SELECT y FROM lm_samples WHERE position_id=?", [id], |r| r.get::<_, i64>(0)).ok())
        };
        assert_eq!(run(1, 45.0, "the coin left the curve"), Some(1), "take profit before graduating");
        assert_eq!(run(2, 45.0, "too many trades for the budget"), Some(1));
        assert_eq!(run(3, 33.0, "the coin left the curve"), None, "still open: censored");
        assert_eq!(run(4, 45.0, FEED_GAP), None);
    }

}
