//! The pattern memory file: stored one minute bars (one compressed blob per symbol and day), the scenarios built from them, the
//! replay ledger and a small key value table. It is its own SQLite file next to the main database (so it follows the data folder),
//! which keeps the replay trades physically apart from the real paper ledger.

use super::features::Row;
use super::indicators::Bar;
use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;
use flate2::Compression;
use rusqlite::{params, Connection};
use std::io::{Read, Write};
use std::sync::Mutex;

pub const FILE: &str = "pattern-memory.sqlite";
/// How replay trades are made. Rows of an older kind stay in the file but count nowhere. 2: lanes no longer share money or symbol room.
/// 3: an entry fills at the next minute's open, not at the close of the bar that made the signal.
pub const REPLAY_MODEL: i64 = 3;

pub fn pack(raw: &[u8]) -> Vec<u8> {
    let mut e = ZlibEncoder::new(Vec::new(), Compression::new(6));
    let _ = e.write_all(raw);
    e.finish().unwrap_or_default()
}

pub fn unpack(blob: &[u8]) -> Option<Vec<u8>> {
    let mut out = vec![];
    ZlibDecoder::new(blob).read_to_end(&mut out).ok()?;
    Some(out)
}

const BAR_BYTES: usize = 2 + 5 * 4;

/// One day of one minute bars: first start time, then per bar the minute offset (u16) and o h l c v as f32.
pub fn encode_bars(bars: &[Bar]) -> Vec<u8> {
    let Some(first) = bars.first() else { return pack(&[]) };
    let mut b = Vec::with_capacity(8 + bars.len() * BAR_BYTES);
    b.extend_from_slice(&first.t.to_le_bytes());
    for x in bars {
        let off = ((x.t - first.t) / 60_000).clamp(0, u16::MAX as i64) as u16;
        b.extend_from_slice(&off.to_le_bytes());
        for f in [x.o, x.h, x.l, x.c, x.v] {
            b.extend_from_slice(&(f as f32).to_le_bytes());
        }
    }
    pack(&b)
}

pub fn decode_bars(blob: &[u8]) -> Vec<Bar> {
    let Some(raw) = unpack(blob) else { return vec![] };
    if raw.len() < 8 {
        return vec![];
    }
    let t0 = i64::from_le_bytes(raw[..8].try_into().unwrap());
    raw[8..]
        .chunks_exact(BAR_BYTES)
        .map(|c| {
            let f = |i: usize| f32::from_le_bytes(c[2 + i * 4..6 + i * 4].try_into().unwrap()) as f64;
            Bar { t: t0 + u16::from_le_bytes([c[0], c[1]]) as i64 * 60_000, o: f(0), h: f(1), l: f(2), c: f(3), v: f(4) }
        })
        .collect()
}

pub fn encode_daily(bars: &[Bar]) -> Vec<u8> {
    let mut b = Vec::with_capacity(bars.len() * 48);
    for x in bars {
        for v in [x.t as f64, x.o, x.h, x.l, x.c, x.v] {
            b.extend_from_slice(&v.to_le_bytes());
        }
    }
    pack(&b)
}

pub fn decode_daily(blob: &[u8]) -> Vec<Bar> {
    let Some(raw) = unpack(blob) else { return vec![] };
    raw.chunks_exact(48)
        .map(|c| {
            let f = |i: usize| f64::from_le_bytes(c[i * 8..i * 8 + 8].try_into().unwrap());
            Bar { t: f(0) as i64, o: f(1), h: f(2), l: f(3), c: f(4), v: f(5) }
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq)]
pub struct TradeRec {
    /// "live" (a copy of a real paper trade, for learning) or "replay" (time travel).
    pub src: String,
    pub day: i32,
    pub lane: String,
    pub symbol: String,
    pub entry_ms: i64,
    pub exit_ms: i64,
    pub entry_px: f64,
    pub exit_px: f64,
    pub shares: f64,
    pub fees: f64,
    pub pnl: f64,
    pub ret: f64,
    pub reason: String,
    /// The vote the pattern memory gave at entry: "boost", "neutral", "reduce", "skip" or "" when there was none.
    pub vote: String,
    pub regime: String,
    /// Slippage charged on both sides together, in basis points, when it was recorded.
    pub slip_bps: Option<f64>,
}

/// Changes to stored data, tracked with PRAGMA user_version. Add new steps at the end, never edit a released one.
type Migration = fn(&Connection) -> rusqlite::Result<()>;

fn add_column(c: &Connection, table: &str, col: &str, decl: &str) -> rusqlite::Result<()> {
    let n: i64 = c.query_row(&format!("SELECT COUNT(*) FROM pragma_table_info('{table}') WHERE name=?"), params![col], |r| r.get(0))?;
    if n == 0 {
        c.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {col} {decl}"))?;
    }
    Ok(())
}

const MIGRATIONS: &[Migration] = &[
    // 1: the event calendar was wrong from 2025 on, and stored patterns carry an event flag: drop them so they are built again
    // from the stored minute bars (day 20089 is 2025-01-01)
    |c| c.execute_batch("DELETE FROM scen WHERE day >= 20089;"),
    // 2: replay rows say how they were made
    |c| {
        add_column(c, "trade_log", "model", "INTEGER NOT NULL DEFAULT 1")?;
        add_column(c, "replay_days", "model", "INTEGER NOT NULL DEFAULT 1")
    },
    // 3: what each trade was charged in slippage
    |c| add_column(c, "trade_log", "slip_bps", "REAL"),
];

fn migrate(c: &Connection) -> Result<(), String> {
    let cur: usize = c.query_row("PRAGMA user_version", [], |r| r.get(0)).map_err(|e| format!("pattern memory version: {e}"))?;
    for (i, step) in MIGRATIONS.iter().enumerate().skip(cur) {
        c.execute_batch("BEGIN")
            .and_then(|_| step(c))
            .and_then(|_| c.execute_batch(&format!("PRAGMA user_version={}; COMMIT", i + 1)))
            .map_err(|e| {
                let _ = c.execute_batch("ROLLBACK");
                format!("pattern memory update {}: {e}", i + 1)
            })?;
    }
    Ok(())
}

pub struct MemStore {
    conn: Mutex<Connection>,
    path: String,
}

impl MemStore {
    pub fn open(path: &str) -> Result<MemStore, String> {
        let conn = if path == ":memory:" { Connection::open_in_memory() } else { Connection::open(path) }.map_err(|e| format!("pattern memory file: {e}"))?;
        if path != ":memory:" {
            let _ = conn.execute_batch("PRAGMA synchronous=NORMAL;");
        }
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS bars(sym TEXT NOT NULL, day INTEGER NOT NULL, kind TEXT NOT NULL, feed TEXT, blob BLOB NOT NULL, PRIMARY KEY(sym, day, kind)) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS scen(sym TEXT NOT NULL, day INTEGER NOT NULL, feed TEXT, blob BLOB NOT NULL, PRIMARY KEY(sym, day)) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS meta(k TEXT PRIMARY KEY, v TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS trade_log(id INTEGER PRIMARY KEY AUTOINCREMENT, src TEXT NOT NULL, day INTEGER NOT NULL, lane TEXT, symbol TEXT,
                entry_ms INTEGER, exit_ms INTEGER, entry_px REAL, exit_px REAL, shares REAL, fees REAL, pnl REAL, ret REAL, reason TEXT, vote TEXT, regime TEXT);
             CREATE INDEX IF NOT EXISTS trade_log_src ON trade_log(src, day);
             CREATE TABLE IF NOT EXISTS replay_days(day INTEGER PRIMARY KEY, ts INTEGER, regime TEXT, trades INTEGER, wins INTEGER, pnl REAL, speed REAL);",
        )
        .map_err(|e| format!("pattern memory tables: {e}"))?;
        migrate(&conn)?;
        Ok(MemStore { conn: Mutex::new(conn), path: path.to_string() })
    }

    fn with<T>(&self, f: impl FnOnce(&Connection) -> T) -> T {
        f(&self.conn.lock().unwrap())
    }

    // ---- bars

    pub fn put_bars(&self, sym: &str, day: i32, feed: &str, bars: &[Bar]) {
        let blob = encode_bars(bars);
        self.with(|c| {
            let _ = c.execute("INSERT OR REPLACE INTO bars(sym,day,kind,feed,blob) VALUES(?,?,'m1',?,?)", params![sym, day, feed, blob]);
        });
    }

    pub fn get_bars(&self, sym: &str, day: i32) -> Option<Vec<Bar>> {
        self.with(|c| c.query_row("SELECT blob FROM bars WHERE sym=? AND day=? AND kind='m1'", params![sym, day], |r| r.get::<_, Vec<u8>>(0)).ok()).map(|b| decode_bars(&b))
    }

    pub fn bar_feed(&self, sym: &str, day: i32) -> Option<String> {
        self.with(|c| c.query_row("SELECT feed FROM bars WHERE sym=? AND day=? AND kind='m1'", params![sym, day], |r| r.get::<_, Option<String>>(0)).ok().flatten())
    }

    pub fn bar_days(&self, sym: &str) -> Vec<i32> {
        self.with(|c| {
            let mut st = c.prepare("SELECT day FROM bars WHERE sym=? AND kind='m1' ORDER BY day").unwrap();
            st.query_map(params![sym], |r| r.get::<_, i32>(0)).map(|x| x.flatten().collect()).unwrap_or_default()
        })
    }

    pub fn put_daily(&self, sym: &str, bars: &[Bar]) {
        let blob = encode_daily(bars);
        self.with(|c| {
            let _ = c.execute("INSERT OR REPLACE INTO bars(sym,day,kind,feed,blob) VALUES(?,0,'d1','',?)", params![sym, blob]);
        });
    }

    pub fn get_daily(&self, sym: &str) -> Vec<Bar> {
        self.with(|c| c.query_row("SELECT blob FROM bars WHERE sym=? AND day=0 AND kind='d1'", params![sym], |r| r.get::<_, Vec<u8>>(0)).ok()).map(|b| decode_daily(&b)).unwrap_or_default()
    }

    // ---- scenarios

    pub fn put_scen(&self, sym: &str, day: i32, feed: &str, rows: &[Row]) {
        let blob = super::features::encode_rows(rows);
        self.with(|c| {
            let _ = c.execute("INSERT OR REPLACE INTO scen(sym,day,feed,blob) VALUES(?,?,?,?)", params![sym, day, feed, blob]);
        });
    }

    pub fn scen_days(&self, sym: &str) -> Vec<i32> {
        self.with(|c| {
            let mut st = c.prepare("SELECT day FROM scen WHERE sym=? ORDER BY day").unwrap();
            st.query_map(params![sym], |r| r.get::<_, i32>(0)).map(|x| x.flatten().collect()).unwrap_or_default()
        })
    }

    /// Every scenario of a symbol from `from_day` on, oldest first.
    pub fn load_scen(&self, sym: &str, from_day: i32) -> Vec<Row> {
        self.with(|c| {
            let mut st = c.prepare("SELECT day, blob FROM scen WHERE sym=? AND day>=? ORDER BY day").unwrap();
            let it = st.query_map(params![sym, from_day], |r| Ok((r.get::<_, i32>(0)?, r.get::<_, Vec<u8>>(1)?)));
            let mut out = vec![];
            if let Ok(it) = it {
                for (d, b) in it.flatten() {
                    out.extend(super::features::decode_rows(d, &b));
                }
            }
            out
        })
    }

    /// Delete everything older than `before_day` (the retention setting). Returns the number of days removed.
    pub fn prune(&self, before_day: i32) -> usize {
        self.with(|c| {
            let a = c.execute("DELETE FROM scen WHERE day<?", params![before_day]).unwrap_or(0);
            let b = c.execute("DELETE FROM bars WHERE kind='m1' AND day<?", params![before_day]).unwrap_or(0);
            a.max(b)
        })
    }

    pub fn size_bytes(&self) -> u64 {
        self.with(|c| {
            let pc: i64 = c.query_row("PRAGMA page_count", [], |r| r.get(0)).unwrap_or(0);
            let ps: i64 = c.query_row("PRAGMA page_size", [], |r| r.get(0)).unwrap_or(4096);
            (pc * ps).max(0) as u64
        })
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    // ---- meta

    pub fn meta_get(&self, k: &str) -> Option<String> {
        self.with(|c| c.query_row("SELECT v FROM meta WHERE k=?", params![k], |r| r.get(0)).ok())
    }

    pub fn meta_set(&self, k: &str, v: &str) {
        self.with(|c| {
            let _ = c.execute("INSERT OR REPLACE INTO meta(k,v) VALUES(?,?)", params![k, v]);
        });
    }

    // ---- trades

    pub fn add_trade(&self, t: &TradeRec) {
        self.with(|c| {
            let _ = c.execute(
                "INSERT INTO trade_log(src,day,lane,symbol,entry_ms,exit_ms,entry_px,exit_px,shares,fees,pnl,ret,reason,vote,regime,model,slip_bps) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
                params![t.src, t.day, t.lane, t.symbol, t.entry_ms, t.exit_ms, t.entry_px, t.exit_px, t.shares, t.fees, t.pnl, t.ret, t.reason, t.vote, t.regime, REPLAY_MODEL, t.slip_bps],
            );
        });
    }

    /// Forget the replayed trades of one day, before that day is recorded again.
    pub fn drop_replay_day(&self, day: i32) {
        self.with(|c| {
            let _ = c.execute("DELETE FROM trade_log WHERE src='replay' AND day=?", params![day]);
        });
    }

    pub fn trades(&self, src: &str) -> Vec<TradeRec> {
        self.with(|c| {
            let mut st = c.prepare("SELECT src,day,lane,symbol,entry_ms,exit_ms,entry_px,exit_px,shares,fees,pnl,ret,reason,vote,regime,slip_bps FROM trade_log WHERE src=? AND (src<>'replay' OR model=?) ORDER BY day, exit_ms").unwrap();
            st.query_map(params![src, REPLAY_MODEL], |r| {
                Ok(TradeRec { src: r.get(0)?, day: r.get(1)?, lane: r.get(2)?, symbol: r.get(3)?, entry_ms: r.get(4)?, exit_ms: r.get(5)?, entry_px: r.get(6)?, exit_px: r.get(7)?, shares: r.get(8)?, fees: r.get(9)?, pnl: r.get(10)?, ret: r.get(11)?, reason: r.get(12)?, vote: r.get::<_, Option<String>>(13)?.unwrap_or_default(), regime: r.get::<_, Option<String>>(14)?.unwrap_or_default(), slip_bps: r.get(15)? })
            })
            .map(|x| x.flatten().collect())
            .unwrap_or_default()
        })
    }

    /// (lane, trades, wins, pnl) of one source, best pnl first.
    pub fn lane_stats(&self, src: &str) -> Vec<(String, u32, u32, f64)> {
        self.with(|c| {
            let mut st = c.prepare("SELECT lane, COUNT(*), SUM(CASE WHEN pnl>0 THEN 1 ELSE 0 END), COALESCE(SUM(pnl),0) FROM trade_log WHERE src=? AND (src<>'replay' OR model=?) GROUP BY lane ORDER BY 4 DESC").unwrap();
            st.query_map(params![src, REPLAY_MODEL], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).map(|x| x.flatten().collect()).unwrap_or_default()
        })
    }

    pub fn trade_count(&self, src: &str) -> i64 {
        self.with(|c| c.query_row("SELECT COUNT(*) FROM trade_log WHERE src=? AND (src<>'replay' OR model=?)", params![src, REPLAY_MODEL], |r| r.get(0)).unwrap_or(0))
    }

    pub fn add_replay_day(&self, day: i32, ts: i64, regime: &str, trades: u32, wins: u32, pnl: f64, speed: f64) {
        self.with(|c| {
            let _ = c.execute("INSERT OR REPLACE INTO replay_days(day,ts,regime,trades,wins,pnl,speed,model) VALUES(?,?,?,?,?,?,?,?)", params![day, ts, regime, trades, wins, pnl, speed, REPLAY_MODEL]);
        });
    }

    /// (day, regime, trades, wins, pnl) for every replayed day.
    pub fn replay_days(&self) -> Vec<(i32, String, u32, u32, f64)> {
        self.with(|c| {
            let mut st = c.prepare("SELECT day, COALESCE(regime,''), trades, wins, pnl FROM replay_days WHERE model=? ORDER BY day").unwrap();
            st.query_map(params![REPLAY_MODEL], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))).map(|x| x.flatten().collect()).unwrap_or_default()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stocks::features::tests::{fake_day, D};
    use crate::stocks::features::{build_day, DayContext};

    #[test]
    fn bars_round_trip_with_f32_precision() {
        let bars = fake_day(D, 512.34, 0.1);
        let blob = encode_bars(&bars);
        assert!(blob.len() < bars.len() * BAR_BYTES, "{}", blob.len());
        let back = decode_bars(&blob);
        assert_eq!(back.len(), bars.len());
        assert_eq!(back[10].t, bars[10].t);
        assert!((back[10].c - bars[10].c).abs() < 1e-3);
        assert!(decode_bars(b"nope").is_empty());
        let d = vec![Bar { t: 1_700_000_000_000, o: 1.5, h: 2.0, l: 1.0, c: 1.75, v: 99.0 }];
        assert_eq!(decode_daily(&encode_daily(&d)), d);
    }

    #[test]
    fn the_store_keeps_days_scenarios_and_trades() {
        let s = MemStore::open(":memory:").unwrap();
        let bars = fake_day(D, 500.0, 0.1);
        s.put_bars("SPY", 100, "sip", &bars);
        assert_eq!(s.bar_days("SPY"), vec![100]);
        assert_eq!(s.get_bars("SPY", 100).unwrap().len(), 390);
        assert!(s.get_bars("SPY", 101).is_none());
        let rows = build_day(&bars, &DayContext::blank(D));
        s.put_scen("SPY", 100, "sip", &rows);
        s.put_scen("SPY", 101, "sip", &rows);
        assert_eq!(s.load_scen("SPY", 101).len(), rows.len());
        assert_eq!(s.prune(101), 1);
        assert!(s.bar_days("SPY").is_empty() && s.scen_days("SPY") == vec![101]);
        s.meta_set("a", "b");
        assert_eq!(s.meta_get("a").as_deref(), Some("b"));
        let t = TradeRec { src: "replay".into(), day: 5, lane: "orb5".into(), symbol: "SPY".into(), entry_ms: 1, exit_ms: 2, entry_px: 1.0, exit_px: 2.0, shares: 3.0, fees: 0.1, pnl: 2.9, ret: 0.9, reason: "stop".into(), vote: "boost".into(), regime: "rally".into(), slip_bps: Some(4.0) };
        s.add_trade(&t);
        assert_eq!(s.trades("replay"), vec![t]);
        assert!(s.trades("live").is_empty());
        s.add_replay_day(5, 9, "rally", 1, 1, 2.9, 60.0);
        assert_eq!(s.replay_days().len(), 1);
    }

    #[test]
    fn an_older_file_drops_the_patterns_tagged_with_the_wrong_events_once() {
        let path = std::env::temp_dir().join(format!("ct-pm-mig-{}.sqlite", std::process::id()));
        let p = path.to_string_lossy().to_string();
        let _ = std::fs::remove_file(&path);
        let rows = build_day(&fake_day(D, 500.0, 0.1), &DayContext::blank(D));
        {
            let s = MemStore::open(&p).unwrap();
            s.put_scen("SPY", 20_000, "iex", &rows);
            s.put_scen("SPY", 20_500, "iex", &rows);
            s.with(|c| c.execute_batch("PRAGMA user_version=0").unwrap());
        }
        let s = MemStore::open(&p).unwrap();
        assert_eq!(s.scen_days("SPY"), vec![20_000]);
        s.put_scen("SPY", 20_500, "iex", &rows);
        drop(s);
        assert_eq!(MemStore::open(&p).unwrap().scen_days("SPY"), vec![20_000, 20_500], "only once");
        assert_eq!(crate::stocks::calendar::days_from_civil(2025, 1, 1), 20_089);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn the_size_stays_small_for_ten_years_of_two_symbols() {
        // one real looking day of rows costs this many bytes after compression; scale by 2520 days and two symbols
        let rows = build_day(&fake_day(D, 500.0, 0.3), &DayContext::blank(D));
        let per_day = encode_rows_len(&rows) + encode_bars(&fake_day(D, 500.0, 0.3)).len();
        let ten_years_two_symbols = per_day * 2520 * 2;
        assert!(ten_years_two_symbols < 300_000_000, "{ten_years_two_symbols} bytes");
        // the in memory index: bytes per row times rows
        let rows_total = 76usize * 2520 * 2;
        assert!(rows_total * std::mem::size_of::<Row>() < 150_000_000);
    }

    fn encode_rows_len(r: &[Row]) -> usize {
        crate::stocks::features::encode_rows(r).len()
    }
}
