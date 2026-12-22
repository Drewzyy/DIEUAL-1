use super::*;
use std::sync::Arc;

fn dir(name: &str) -> PathBuf {
    let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let d = std::env::temp_dir().join(format!("ct-brain-{name}-{n}"));
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// A computer with its own data folder, with the tables the app's parts create on first use.
fn computer(name: &str) -> (PathBuf, Arc<Db>) {
    let d = dir(name);
    let db = Arc::new(Db::open(&d.join(crate::datadir::DB_FILE).to_string_lossy()).unwrap());
    crate::curriculum::init(&db);
    let cfg = crate::config::Config::from_json(include_str!("../../../config.json")).unwrap();
    let _ = crate::learning::Learner::new(db.clone(), None, &cfg);
    let _ = crate::xmon::follow::Follow::new(db.clone(), Default::default());
    (d, db)
}

fn sql(db: &Db, q: &str) {
    db.with_conn(|c| c.execute_batch(q)).unwrap_or_else(|x| panic!("{q}: {x}"));
}

fn one<T: rusqlite::types::FromSql>(db: &Db, q: &str) -> T {
    db.with_conn(|c| c.query_row(q, [], |r| r.get(0))).unwrap_or_else(|x| panic!("{q}: {x}"))
}

const SECRETS: &[&str] = &["PAIRTOKEN-7f3a", "PAIRCODE-991", "helius-SECRET-KEY-123456", "discord-SECRET-TOKEN", "me@example-secret.com", "ENC-FILE-SECRET"];

/// What a Mac that has been trading for a while holds.
fn learned(d: &Path, db: &Db) {
    sql(db, "INSERT INTO positions(id,lane,mint,symbol,state,kind,entry_ms,size_sol,pnl_sol) VALUES
        (1,'explorer','M1','A','CLOSED','trade',1000,0.1,0.05),
        (2,'momentum','M2','B','CLOSED','trade',2000,0.1,-0.02),
        (3,'momentum','M3','C','OPEN','trade',3000,0.1,NULL)");
    sql(db, "INSERT INTO lm_samples(position_id,ts,lane,x,y,ret) VALUES(1,1000,'explorer',x'00112233',1,0.5),(2,2000,'momentum',x'44',0,-0.2),(3,3000,'momentum',x'55',NULL,NULL)");
    sql(db, "INSERT INTO journal(position_id,lane,ts,json) VALUES(1,'explorer',1100,'{}'),(2,'momentum',2100,'{}')");
    sql(db, "INSERT INTO twin_trades(pos_id,lane,mint,variant,entry_ms,exit_ms,size_sol,pnl_sol,ret) VALUES(2,'momentum','M2','trail20',2000,2500,0.1,0.01,0.1)");
    sql(db, "INSERT INTO alloc_trades(pos_id,lane,mint,ts,pnl_sol,ret) VALUES(1,'explorer','M1',1100,0.05,0.5)");
    sql(db, "INSERT INTO creators(wallet,blacklisted,reason,ts) VALUES('RUGGER',1,'rugged',5),('OK',0,'',5)");
    sql(db, "INSERT INTO funders(wallet,funder,checked_ms,status) VALUES('W','F',5,'ok')");
    sql(db, "INSERT INTO stock_trades(id,lane,symbol,shares,entry_ms,entry_px,state) VALUES(1,'orb5','SPY',2,10,500,'closed'),(2,'orb5','QQQ',2,20,400,'open')");
    sql(db, "INSERT INTO stock_twins(parent,lane,exit,symbol,ts,ret) VALUES(1,'orb5','hold','SPY',11,0.01)");
    sql(db, "INSERT INTO xf_accounts(handle,added_ms,source) VALUES('someone',5,'user')");
    for (k, v) in [
        ("lm.model", "{\"w\":[1,2,3]}"),
        
        ("entry_real:2", "31.5"),
        ("lane.paused:dip", "losing"),
        ("ui.dashboardLayout", "[1]"),
        ("vault.settings", "{\"path\":\"/Users/sam/Obsidian\",\"trades\":false}"),
        ("notify.settings", "{\"discord\":{\"configured\":true,\"events\":{}},\"webhook\":{\"configured\":false,\"events\":{}}}"),
        ("ext.token", SECRETS[0]),
        ("ext.pair", SECRETS[1]),
        ("stocks.sec_email", SECRETS[4]),
        ("notify.err.discord", SECRETS[3]),
        ("helius.usage", "{}"),
        ("killed", "123"),
    ] {
        db.kv_set(k, v);
    }
    // stored results and notes can quote a folder of this computer
    let folder = d.to_string_lossy().to_string();
    db.kv_set("lab.last", &serde_json::json!({"error": format!("could not read {folder}/recordings/x.gz")}).to_string());
    sql(db, &format!("INSERT INTO learning_notes(ts,kind,text) VALUES(1,'lab','saved under {folder}/logs')"));
    // secrets in files of the data folder are never read
    std::fs::write(d.join("helius.key.enc"), SECRETS[5]).unwrap();
    std::fs::write(d.join("config.json"), format!("{{\"rpcUrl\":\"https://x/?api-key={}\"}}", SECRETS[2])).unwrap();
    let pm = crate::stocks::store::MemStore::open(&d.join(crate::stocks::store::FILE).to_string_lossy()).unwrap();
    drop(pm);
    let pm = Connection::open(d.join(crate::stocks::store::FILE)).unwrap();
    pm.execute_batch("INSERT INTO bars(sym,day,kind,feed,blob) VALUES('SPY',1,'m1','iex',x'01'); INSERT INTO scen(sym,day,feed,blob) VALUES('SPY',1,'iex',x'02');
        INSERT INTO trade_log(src,day,lane,symbol,entry_ms,pnl) VALUES('replay',1,'orb5','SPY',5,1.5); INSERT INTO replay_days(day,ts,trades) VALUES(1,9,1);").unwrap();
    let notes = d.join("vault").join(crate::vault::FOLDER);
    std::fs::create_dir_all(notes.join("Trades")).unwrap();
    std::fs::write(notes.join("Memory.md"), "# Memory\r\nline two\r\n").unwrap();
    std::fs::write(notes.join("Trades").join("one.md"), "trade").unwrap();
    std::fs::write(notes.join("keys.txt"), SECRETS[2]).unwrap();
    std::fs::write(d.join("vault").join("my diary.md"), "private, not the bot's").unwrap();
}

fn export_from(d: &Path, db: &Db, opts: ExportOpts) -> (PathBuf, Summary) {
    let out = d.join("me.ctbrain");
    let s = export(db, &d.join(crate::stocks::store::FILE), Some(&d.join("vault")), &out, opts, 7_000, "0.1.99").unwrap();
    (out, s)
}

const ALL: ExportOpts = ExportOpts { pattern_memory: true, vault: true };

#[test]
fn a_brain_moves_to_a_fresh_computer_with_everything_learned() {
    let (mac, a) = computer("mac");
    learned(&mac, &a);
    let (file, s) = export_from(&mac, &a, ALL);
    assert_eq!(s.schema, SCHEMA_VERSION);
    assert_eq!(s.vault_files, 2);
    assert!(s.items.iter().any(|i| i.label == TRADES && i.count == 2), "{:?}", s.items);
    assert!(!mac.join("me.ctbrain.tmp").exists());

    let (win, b) = computer("win");
    let vault = import_vault_dir(&b, &win);
    let r = import(&b, &win, &vault, &file, Mode::Merge, 8_000).unwrap();
    assert_eq!(added_map(&r)[TRADES], 2);
    assert_eq!(one::<i64>(&b, "SELECT COUNT(*) FROM positions"), 2, "the open position stayed on the Mac");
    assert_eq!(one::<i64>(&b, "SELECT COUNT(*) FROM lm_samples"), 2);
    assert_eq!(one::<i64>(&b, "SELECT COUNT(*) FROM journal j JOIN positions p ON p.id=j.position_id AND p.lane=j.lane"), 2);
    assert_eq!(one::<i64>(&b, "SELECT COUNT(*) FROM twin_trades t JOIN positions p ON p.id=t.pos_id AND p.mint=t.mint"), 1);
    assert_eq!(one::<i64>(&b, "SELECT blacklisted FROM creators WHERE wallet='RUGGER'"), 1);
    assert_eq!(one::<i64>(&b, "SELECT COUNT(*) FROM stock_trades"), 1);
    assert_eq!(one::<i64>(&b, "SELECT COUNT(*) FROM stock_twins w JOIN stock_trades t ON t.id=w.parent"), 1);
    assert_eq!(one::<String>(&b, "SELECT handle FROM xf_accounts"), "someone");
    assert_eq!(b.kv_get("lm.model").as_deref(), Some("{\"w\":[1,2,3]}"));
    assert!(b.kv_get("lab.last").unwrap().contains("(folder)/recordings"));
    let new_id: i64 = one(&b, "SELECT id FROM positions WHERE mint='M2'");
    assert_eq!(b.kv_get(&format!("entry_real:{new_id}")).as_deref(), Some("31.5"));
    assert!(!b.kv_get("vault.settings").unwrap().contains("/Users/"), "no path from the other computer");
    assert!(b.kv_get("notify.settings").unwrap().contains("\"configured\":false"));
    assert!(!b.kv_get("notify.settings").unwrap().contains("\"configured\":true"));
    assert!(b.kv_get("killed").is_none());
    let pm = Connection::open(win.join(crate::stocks::store::FILE)).unwrap();
    for t in ["bars", "scen", "trade_log", "replay_days"] {
        assert_eq!(count(&pm, t), 1, "{t}");
    }
    let memory = std::fs::read(vault.join(crate::vault::FOLDER).join("Memory.md")).unwrap();
    assert_eq!(memory, b"# Memory\r\nline two\r\n");
    assert!(vault.join(crate::vault::FOLDER).join("Trades").join("one.md").is_file());
    assert!(Path::new(&r.backup).is_file());
    assert!(!win.join("brain-import.tmp").exists());
}

#[test]
fn no_key_token_or_address_is_in_the_export() {
    let (mac, a) = computer("secrets");
    learned(&mac, &a);
    let (file, _) = export_from(&mac, &a, ALL);
    let bytes = std::fs::read(&file).unwrap();
    let hay = String::from_utf8_lossy(&bytes);
    for s in SECRETS {
        assert!(!hay.contains(s), "{s} is in the export");
    }
    assert!(!hay.contains("/Users/sam"), "no absolute path");
    assert!(!hay.contains(mac.to_string_lossy().as_ref()), "no path of this computer, even inside a stored result");
    assert!(hay.contains("(folder)/recordings"));
    assert!(!hay.contains("private, not the bot's"), "only the bot's own notes folder travels");
    for k in ["ext.token", "ext.pair", "stocks.sec_email"] {
        let c = Connection::open(&file).unwrap();
        assert_eq!(c.query_row("SELECT COUNT(*) FROM kv WHERE k=?", [k], |r| r.get::<_, i64>(0)).unwrap(), 0, "{k}");
    }
}

#[test]
fn merging_twice_and_merging_into_a_used_computer_never_duplicates() {
    let (mac, a) = computer("merge-mac");
    learned(&mac, &a);
    let (file, _) = export_from(&mac, &a, ALL);
    let (win, b) = computer("merge-win");
    // the Windows computer has its own history, using the same position numbers as the Mac, and one trade both have
    sql(&b, "INSERT INTO positions(id,lane,mint,symbol,state,kind,entry_ms,size_sol) VALUES(1,'momentum','W1','Z','CLOSED','trade',500,0.1),(2,'explorer','M1','A','CLOSED','trade',1000,0.1)");
    sql(&b, "INSERT INTO lm_samples(position_id,ts,lane,x,y) VALUES(1,500,'momentum',x'99',1)");
    sql(&b, "INSERT INTO creators(wallet,blacklisted,ts) VALUES('RUGGER',0,9),('MINE',1,9)");
    let vault = import_vault_dir(&b, &win);
    std::fs::create_dir_all(vault.join(crate::vault::FOLDER)).unwrap();
    std::fs::write(vault.join(crate::vault::FOLDER).join("Memory.md"), "windows memory").unwrap();
    import(&b, &win, &vault, &file, Mode::Merge, 8_000).unwrap();
    let again = import(&b, &win, &vault, &file, Mode::Merge, 9_000).unwrap();
    assert!(again.added.is_empty(), "{:?}", again.added);
    assert_eq!(one::<i64>(&b, "SELECT COUNT(*) FROM positions"), 3, "W1, M1 (both had it) and M2");
    assert_eq!(one::<i64>(&b, "SELECT COUNT(*) FROM lm_samples"), 3);
    assert_eq!(one::<i64>(&b, "SELECT COUNT(*) FROM lm_samples s JOIN positions p ON p.id=s.position_id AND p.lane=s.lane AND p.entry_ms=s.ts"), 3);
    assert_eq!(one::<i64>(&b, "SELECT COUNT(*) FROM journal"), 2);
    assert_eq!(one::<i64>(&b, "SELECT COUNT(*) FROM twin_trades"), 1);
    assert_eq!(one::<i64>(&b, "SELECT COUNT(*) FROM stock_twins"), 1);
    assert_eq!(one::<i64>(&b, "SELECT COUNT(*) FROM creators WHERE blacklisted=1"), 2, "a blacklist from either side stays");
    let pm = Connection::open(win.join(crate::stocks::store::FILE)).unwrap();
    assert_eq!(count(&pm, "trade_log"), 1);
    assert_eq!(std::fs::read_to_string(vault.join(crate::vault::FOLDER).join("Memory.md")).unwrap(), "windows memory");
}

#[test]
fn replace_makes_the_history_the_same_as_the_file() {
    let (mac, a) = computer("rep-mac");
    learned(&mac, &a);
    let (file, _) = export_from(&mac, &a, ALL);
    let (win, b) = computer("rep-win");
    sql(&b, "INSERT INTO positions(id,lane,mint,symbol,state,kind,entry_ms) VALUES(9,'momentum','W1','Z','CLOSED','trade',500)");
    sql(&b, "INSERT INTO creators(wallet,blacklisted,ts) VALUES('MINE',1,9)");
    b.kv_set("lm.state", "old");
    b.kv_set("ext.token", "windows-pairing");
    let vault = import_vault_dir(&b, &win);
    import(&b, &win, &vault, &file, Mode::Replace, 8_000).unwrap();
    assert_eq!(one::<i64>(&b, "SELECT COUNT(*) FROM positions WHERE mint='W1'"), 0);
    assert_eq!(one::<i64>(&b, "SELECT COUNT(*) FROM positions"), 2);
    assert_eq!(one::<i64>(&b, "SELECT COUNT(*) FROM creators WHERE wallet='MINE'"), 0);
    assert!(b.kv_get("lm.state").is_none());
    assert_eq!(b.kv_get("ext.token").as_deref(), Some("windows-pairing"), "this computer's own pairing is untouched");
}

#[test]
fn import_is_refused_while_a_position_is_open_and_nothing_changes() {
    let (mac, a) = computer("open-mac");
    learned(&mac, &a);
    let (file, _) = export_from(&mac, &a, ExportOpts::default());
    let (win, b) = computer("open-win");
    sql(&b, "INSERT INTO positions(lane,mint,symbol,state,kind,entry_ms) VALUES('momentum','W','Z','OPEN','trade',1)");
    let err = import(&b, &win, &win.join("v"), &file, Mode::Replace, 1).unwrap_err();
    assert!(err.contains("Close the open paper positions"), "{err}");
    assert_eq!(one::<i64>(&b, "SELECT COUNT(*) FROM positions"), 1);
}

#[test]
fn without_the_big_options_the_replay_record_still_travels() {
    let (mac, a) = computer("small-mac");
    learned(&mac, &a);
    let (file, s) = export_from(&mac, &a, ExportOpts::default());
    assert!(!s.pattern_memory && s.vault_files == 0);
    let (win, b) = computer("small-win");
    import(&b, &win, &win.join("v"), &file, Mode::Merge, 1).unwrap();
    let pm = Connection::open(win.join(crate::stocks::store::FILE)).unwrap();
    assert_eq!((count(&pm, "trade_log"), count(&pm, "bars"), count(&pm, "scen")), (1, 0, 0));
    assert!(!win.join("v").exists());
}

#[test]
fn an_export_from_an_older_layout_is_upgraded_on_the_way_in() {
    // a file as an older version would have written it: the first database layout (no creator fee, no saved exit plan)
    let d = dir("old");
    let file = d.join("old.ctbrain");
    let c = Connection::open(&file).unwrap();
    c.execute_batch(
        "CREATE TABLE brain_meta(k TEXT PRIMARY KEY, v TEXT NOT NULL); CREATE TABLE brain_vault(rel TEXT PRIMARY KEY, content BLOB NOT NULL);
         INSERT INTO brain_meta VALUES('format','1'),('schema','0'),('tables','positions,kv,creators');
         CREATE TABLE positions(
            id INTEGER PRIMARY KEY AUTOINCREMENT, lane TEXT NOT NULL, mint TEXT NOT NULL, symbol TEXT, creator TEXT, curve TEXT,
            state TEXT NOT NULL, kind TEXT NOT NULL DEFAULT 'trade', entry_ms INTEGER NOT NULL, size_sol REAL, entry_price REAL,
            entry_mcap_usd REAL, sol_usd REAL, tokens_initial REAL, tokens_remaining REAL, realized_sol REAL, gross_exit_sol REAL,
            tokens_sold REAL, fee_pump_fun REAL, fee_pump_portal REAL, fee_tx REAL, fee_priority REAL, fee_jito REAL,
            buy_fixed_sol REAL, failed_sol REAL, peak_price REAL, tranches_done INTEGER, soft_since_ms INTEGER, taper_done INTEGER,
            last_price REAL, sell_fails INTEGER, exit_ms INTEGER, exit_reason TEXT, stages TEXT, pnl_sol REAL, pnl_pct REAL, slippage_pct REAL);
         INSERT INTO positions(lane,mint,symbol,state,entry_ms,pnl_sol) VALUES('momentum','OLD','O','CLOSED',1,0.5);
         CREATE TABLE creators(wallet TEXT PRIMARY KEY, blacklisted INTEGER NOT NULL DEFAULT 0, reason TEXT, ts INTEGER);
         INSERT INTO creators VALUES('R',1,'x',1);
         CREATE TABLE kv(k TEXT PRIMARY KEY, v TEXT);
         INSERT INTO kv VALUES('lm.model','old-model'),('ext.token','forged');",
    )
    .unwrap();
    drop(c);
    let (win, b) = computer("old-win");
    import(&b, &win, &win.join("v"), &file, Mode::Merge, 1).unwrap();
    assert_eq!(one::<String>(&b, "SELECT mint FROM positions"), "OLD");
    assert!(one::<Option<f64>>(&b, "SELECT fee_creator FROM positions").is_none(), "the later column exists, empty");
    assert_eq!(b.kv_get("lm.model").as_deref(), Some("old-model"));
    assert!(b.kv_get("ext.token").is_none(), "a key outside the allow list is ignored even if the file holds it");
}

#[test]
fn files_that_are_not_ours_or_are_newer_are_refused_and_note_paths_stay_inside_the_folder() {
    let d = dir("bad");
    let junk = d.join("junk.ctbrain");
    std::fs::write(&junk, "hello").unwrap();
    assert!(inspect(&junk).unwrap_err().contains("not a Claude Trader"));
    let newer = d.join("newer.ctbrain");
    let c = Connection::open(&newer).unwrap();
    c.execute_batch(&format!("CREATE TABLE brain_meta(k TEXT PRIMARY KEY, v TEXT); INSERT INTO brain_meta VALUES('format','1'),('schema','{}')", SCHEMA_VERSION + 1)).unwrap();
    drop(c);
    assert!(inspect(&newer).unwrap_err().contains("newer version"));
    for bad in ["../x.md", "/etc/x.md", "a\\..\\x.md", "C:/x.md", "a//b.md", "x.exe", "", "a/../../b.md"] {
        assert!(!safe_rel(bad), "{bad}");
    }
    assert!(safe_rel("Trades/2026-12-22 SPY.md"));
}
