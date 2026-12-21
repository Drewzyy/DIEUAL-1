-- Schema of a database made by v0.1.85 (fresh install), dumped from that release. user_version=2
CREATE TABLE decisions(
                id INTEGER PRIMARY KEY AUTOINCREMENT, ts INTEGER NOT NULL, mint TEXT NOT NULL, symbol TEXT,
                stage TEXT NOT NULL, outcome TEXT NOT NULL, reason TEXT NOT NULL, detail TEXT, verdict TEXT);
CREATE INDEX decisions_ts ON decisions(ts);
CREATE INDEX decisions_mint ON decisions(mint);
CREATE TABLE creators(
                wallet TEXT PRIMARY KEY, blacklisted INTEGER NOT NULL DEFAULT 0, reason TEXT, ts INTEGER);
CREATE TABLE tokens_seen(
                mint TEXT PRIMARY KEY, ts INTEGER NOT NULL, name TEXT, symbol TEXT, creator TEXT,
                mcap_sol REAL, trending INTEGER NOT NULL DEFAULT 0);
CREATE TABLE positions(
                id INTEGER PRIMARY KEY AUTOINCREMENT, lane TEXT NOT NULL, mint TEXT NOT NULL, symbol TEXT, creator TEXT, curve TEXT,
                state TEXT NOT NULL, kind TEXT NOT NULL DEFAULT 'trade', entry_ms INTEGER NOT NULL, size_sol REAL, entry_price REAL,
                entry_mcap_usd REAL, sol_usd REAL, tokens_initial REAL, tokens_remaining REAL, realized_sol REAL, gross_exit_sol REAL,
                tokens_sold REAL, fee_pump_fun REAL, fee_pump_portal REAL, fee_tx REAL, fee_priority REAL, fee_jito REAL, fee_creator REAL,
                buy_fixed_sol REAL, failed_sol REAL, peak_price REAL, tranches_done INTEGER, soft_since_ms INTEGER, taper_done INTEGER,
                last_price REAL, sell_fails INTEGER, exit_ms INTEGER, exit_reason TEXT, stages TEXT, pnl_sol REAL, pnl_pct REAL, slippage_pct REAL, plan TEXT);
CREATE INDEX positions_state ON positions(state);
CREATE INDEX positions_mint ON positions(mint);
CREATE INDEX positions_lane_exit ON positions(lane, state, exit_ms);
CREATE INDEX positions_lane_entry ON positions(lane, entry_ms);
CREATE TABLE kv(k TEXT PRIMARY KEY, v TEXT);
CREATE TABLE scores(
                id INTEGER PRIMARY KEY AUTOINCREMENT, ts INTEGER NOT NULL, mint TEXT NOT NULL, symbol TEXT, score REAL NOT NULL,
                picked INTEGER NOT NULL, gates TEXT, trades INTEGER NOT NULL DEFAULT 0, buyers INTEGER NOT NULL DEFAULT 0);
CREATE INDEX scores_ts ON scores(ts);
CREATE TABLE funders(
                wallet TEXT PRIMARY KEY, funder TEXT NOT NULL DEFAULT '', funded_ms INTEGER NOT NULL DEFAULT 0,
                lamports INTEGER NOT NULL DEFAULT 0, checked_ms INTEGER NOT NULL, status TEXT NOT NULL);
CREATE INDEX funders_funder ON funders(funder);
CREATE TABLE launch_outcomes(
                mint TEXT PRIMARY KEY, creator TEXT NOT NULL, ts INTEGER NOT NULL, dead INTEGER NOT NULL,
                peak_mcap REAL, end_mcap REAL, buyers INTEGER);
CREATE INDEX launch_outcomes_creator ON launch_outcomes(creator);
CREATE TABLE fill_drift(
                id INTEGER PRIMARY KEY AUTOINCREMENT, lane TEXT NOT NULL, mint TEXT NOT NULL, symbol TEXT, signal_ms INTEGER NOT NULL,
                size_sol REAL, p0 REAL NOT NULL DEFAULT 0, p1 REAL NOT NULL DEFAULT 0, p25 REAL NOT NULL DEFAULT 0);
CREATE INDEX fill_drift_lane ON fill_drift(lane);
CREATE TABLE alloc_trades(
                pos_id INTEGER PRIMARY KEY, lane TEXT NOT NULL, mint TEXT NOT NULL, mode TEXT NOT NULL DEFAULT '', ts INTEGER NOT NULL,
                pnl_sol REAL NOT NULL, ret REAL NOT NULL);
CREATE INDEX alloc_trades_lane ON alloc_trades(lane);
CREATE TABLE twin_trades(
                id INTEGER PRIMARY KEY AUTOINCREMENT, pos_id INTEGER NOT NULL, lane TEXT NOT NULL, mint TEXT NOT NULL, variant TEXT NOT NULL,
                entry_ms INTEGER NOT NULL, exit_ms INTEGER NOT NULL, size_sol REAL NOT NULL, pnl_sol REAL NOT NULL, ret REAL NOT NULL,
                reason TEXT NOT NULL DEFAULT '', truncated INTEGER NOT NULL DEFAULT 0);
CREATE INDEX twin_trades_exit ON twin_trades(exit_ms);
CREATE TABLE alloc_entries(
                pos_id INTEGER PRIMARY KEY, lane TEXT NOT NULL, mint TEXT NOT NULL, ts INTEGER NOT NULL);
CREATE INDEX alloc_entries_ts ON alloc_entries(ts);
CREATE TABLE dep_launches(
                mint TEXT PRIMARY KEY, creator TEXT NOT NULL, ts INTEGER NOT NULL, bonded_ts INTEGER NOT NULL DEFAULT 0);
CREATE INDEX dep_launches_creator ON dep_launches(creator, ts);
CREATE INDEX dep_launches_ts ON dep_launches(ts);
CREATE TABLE dep_grads(mint TEXT PRIMARY KEY, ts INTEGER NOT NULL);
CREATE INDEX dep_grads_ts ON dep_grads(ts);
CREATE TABLE block0_obs(
                mint TEXT PRIMARY KEY, ts INTEGER NOT NULL, day TEXT NOT NULL, create_slot INTEGER NOT NULL DEFAULT 0,
                first_buy_slot INTEGER NOT NULL DEFAULT 0, block0_wallets INTEGER NOT NULL DEFAULT 0, block0_supply_pct REAL NOT NULL DEFAULT 0,
                known_slot INTEGER NOT NULL DEFAULT 0);
CREATE INDEX block0_obs_day ON block0_obs(day);
CREATE TABLE stock_trades(
                id INTEGER PRIMARY KEY AUTOINCREMENT, lane TEXT NOT NULL, symbol TEXT NOT NULL, shares REAL NOT NULL,
                entry_ms INTEGER NOT NULL, entry_px REAL NOT NULL, stop REAL, target REAL, trail REAL, time_stop_ms INTEGER,
                swing INTEGER NOT NULL DEFAULT 0, state TEXT NOT NULL, exit_ms INTEGER, exit_px REAL, fees REAL, pnl REAL, ret REAL,
                reason TEXT, why TEXT, features TEXT);
CREATE INDEX stock_trades_state ON stock_trades(state, lane);
CREATE TABLE stock_twins(
                id INTEGER PRIMARY KEY AUTOINCREMENT, parent INTEGER, lane TEXT NOT NULL, exit TEXT NOT NULL, symbol TEXT, ts INTEGER NOT NULL, ret REAL, pnl REAL);
CREATE TABLE stock_news(
                id TEXT PRIMARY KEY, ts INTEGER NOT NULL, source TEXT, symbols TEXT, headline TEXT, url TEXT, score REAL, class TEXT,
                px0 REAL, ret5 REAL, ret15 REAL, ret60 REAL);
CREATE INDEX stock_news_ts ON stock_news(ts);
CREATE TABLE learning_notes(id INTEGER PRIMARY KEY AUTOINCREMENT, ts INTEGER, kind TEXT, text TEXT, source_url TEXT, mint TEXT);
