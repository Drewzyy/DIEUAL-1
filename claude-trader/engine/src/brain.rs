//! Export and import the "brain": everything the bot has learned, in one portable file (`.ctbrain`), so it can move between computers
//! (Mac to Windows and back).
//!
//! The file is a small SQLite database, so it has no paths, line endings or byte order to differ between systems. It is built by copying
//! a fixed list of tables and settings (an allow list: anything not named here never leaves the computer). Keys and secrets are not in
//! that list and are never read: the Helius, Alpaca and Finnhub keys, the Discord and webhook addresses (all in the system's secure
//! storage or `.enc` files), the Chrome pairing token and the SEC email stay behind. Open positions are not exported either.
//!
//! Import merges (default) or replaces. Merge keeps the trades and history of both computers without duplicates and takes settings and
//! learned values from the file. It refuses while crypto positions are open, and saves a backup of the database first.

use crate::db::{Db, SCHEMA_VERSION};
use rusqlite::{params, params_from_iter, types::Value, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

pub const FORMAT: i64 = 1;
pub const EXTENSION: &str = "ctbrain";

/// Settings and learned values that travel, by exact key.
const KV_KEYS: &[&str] = &[
    "alloc.backfilled", "alloc.changes", "alloc.groups", "alloc.last_league", "alloc.memory_lines", "alloc.note_ts", "alloc.rows", "alloc.settings",
    "boost.enabled", "explore.off", "explore.target", "feed_mode", "helius.dailyBudget", "lab.last", "lane.opts", "lanes.switch", "learn.memory", "learn.tests",
    "lm.memory_lines", "lm.model", "lm.refit", "lm.settings", "lm.state", "market.cryptoEnabled", "market.mode", "notify.settings",
    "notify.updatePingOff.v1", "paper.maxLearning", "paperfill", "recorder.settings", "risk.dailyLossLimitEnabled", "rules.applied",
    "rules.dismissed", "rules.pending", "slice-saved-sol", "stocks.cash", "stocks.reviewedTrades", "stocks.settings", "twins.sets",
    "ui.dashboardLayout", "vault.settings", "xf.discover", "xmon.settings",
];
/// ...and by the start of the key (one value per lane or coin). `entry_real:` is followed by a position number that is renumbered.
const KV_PREFIXES: &[&str] = &["lane.paused:", "lane.reset:", "near-grad:", "reset:", "explore:", "sweep.suggest.", "meta-runner:", "entry_real:"];

fn kv_travels(k: &str) -> bool {
    KV_KEYS.contains(&k) || KV_PREFIXES.iter().any(|p| k.starts_with(p))
}

struct Spec {
    table: &'static str,
    label: &'static str,
    /// What makes two rows the same one (empty: the whole row except `id`).
    key: &'static [&'static str],
    /// The column that holds a crypto position number (renumbered on import; a row whose position did not travel is left out).
    pos_col: Option<&'static str>,
    /// Which rows are exported, and which of this computer's rows "replace" removes.
    closed_only: Option<&'static str>,
}

const fn spec(table: &'static str, label: &'static str, key: &'static [&'static str]) -> Spec {
    Spec { table, label, key, pos_col: None, closed_only: None }
}
const fn child(table: &'static str, label: &'static str, key: &'static [&'static str], pos_col: &'static str) -> Spec {
    Spec { table, label, key, pos_col: Some(pos_col), closed_only: None }
}
const fn closed(table: &'static str, label: &'static str, key: &'static [&'static str], only: &'static str) -> Spec {
    Spec { table, label, key, pos_col: None, closed_only: Some(only) }
}

const TRADES: &str = "Closed paper trades (crypto)";
const STOCK_TRADES: &str = "Closed stock paper trades";
const COMPARISONS: &str = "Exit comparisons";
const MODEL: &str = "Learning model examples and changes";
const JOURNAL: &str = "Trade journal, reviews and notes";
const LANES: &str = "Lane statistics and market history";
const REPUTATION: &str = "Creator and funder reputation";
const X: &str = "Followed X accounts and their record";

/// Order matters: a table that holds position numbers comes after `positions`, `stock_twins` after `stock_trades`.
const TABLES: &[Spec] = &[
    closed("positions", TRADES, &["lane", "mint", "entry_ms"], "state NOT IN ('BUYING','OPEN','SELLING')"),
    closed("stock_trades", STOCK_TRADES, &["lane", "symbol", "entry_ms"], "state<>'open'"),
    closed("boost_paper", TRADES, &["mint", "entry_ms"], "state<>'open'"),
    child("twin_trades", COMPARISONS, &["pos_id", "variant"], "pos_id"),
    spec("stock_twins", COMPARISONS, &["parent", "exit", "ts"]),
    child("lm_samples", MODEL, &["position_id"], "position_id"),
    spec("lm_changes", MODEL, &["ts", "kind", "why"]),
    child("trade_features", MODEL, &["position_id"], "position_id"),
    child("journal", JOURNAL, &["position_id"], "position_id"),
    spec("reviews", JOURNAL, &["ts", "trades", "json"]),
    spec("changes", JOURNAL, &["ts", "json"]),
    spec("learning_notes", JOURNAL, &["ts", "kind", "text"]),
    spec("near_misses", LANES, &["ts", "lane", "gate", "mint"]),
    spec("fill_drift", LANES, &["lane", "mint", "signal_ms"]),
    child("alloc_trades", LANES, &["pos_id"], "pos_id"),
    child("alloc_entries", LANES, &["pos_id"], "pos_id"),
    spec("market_modes", LANES, &["ts", "mode"]),
    spec("trench_coins", LANES, &["mint"]),
    spec("boost_watch", LANES, &["mint"]),
    spec("stock_news", LANES, &["id"]),
    spec("creators", REPUTATION, &["wallet"]),
    spec("funders", REPUTATION, &["wallet"]),
    spec("launch_outcomes", REPUTATION, &["mint"]),
    spec("dep_launches", REPUTATION, &["mint"]),
    spec("dep_grads", REPUTATION, &["mint"]),
    spec("block0_obs", REPUTATION, &["mint"]),
    spec("xf_accounts", X, &["handle"]),
    spec("xf_posts", X, &["post_id"]),
    spec("xf_signals", X, &["handle", "post_id", "ts", "mint"]),
    spec("xf_dismissed", X, &["handle"]),
    spec("x_handles", X, &["rest_id", "handle"]),
    spec("x_follow", X, &["rest_id", "ts"]),
    spec("x_coins", X, &["mint"]),
];

/// The stock pattern memory file's tables. The first two are the replay record and always travel; the rest are big and optional.
const PM_ALWAYS: &[(&str, &[&str])] = &[("trade_log", &["src", "day", "lane", "symbol", "entry_ms"]), ("replay_days", &["day"])];
const PM_BIG: &[(&str, &[&str])] = &[("bars", &["sym", "day", "kind"]), ("scen", &["sym", "day"]), ("meta", &["k"])];

#[derive(Debug, Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ExportOpts {
    pub pattern_memory: bool,
    pub vault: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Mode {
    Merge,
    Replace,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Count {
    pub label: String,
    pub count: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    pub file: String,
    pub format: i64,
    pub schema: i64,
    pub app_version: String,
    pub os: String,
    pub created_ms: i64,
    pub items: Vec<Count>,
    pub pattern_memory: bool,
    pub vault_files: i64,
    pub bytes: u64,
}

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ImportReport {
    pub added: Vec<Count>,
    /// Rows that were already here.
    pub already_here: i64,
    pub settings: i64,
    pub vault_files: i64,
    pub vault_folder: String,
    pub backup: String,
    pub notes: Vec<String>,
}

fn e<T: std::fmt::Display>(what: &str) -> impl Fn(T) -> String + '_ {
    move |err| format!("{what}: {err}")
}

fn tables_of(c: &Connection) -> Result<HashMap<String, String>, String> {
    let mut st = c.prepare("SELECT name, sql FROM sqlite_master WHERE type='table' AND sql IS NOT NULL").map_err(e("read tables"))?;
    let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))).map_err(e("read tables"))?;
    Ok(rows.flatten().collect())
}

fn columns(c: &Connection, table: &str) -> Vec<String> {
    let Ok(mut st) = c.prepare(&format!("PRAGMA table_info({table})")) else { return vec![] };
    st.query_map([], |r| r.get::<_, String>(1)).map(|it| it.flatten().collect()).unwrap_or_default()
}

fn read_rows(c: &Connection, table: &str, cols: &[String], only: Option<&str>) -> Result<Vec<Vec<Value>>, String> {
    let list = cols.iter().map(|x| format!("\"{x}\"")).collect::<Vec<_>>().join(",");
    let w = only.map(|w| format!(" WHERE {w}")).unwrap_or_default();
    let mut st = c.prepare(&format!("SELECT {list} FROM {table}{w}")).map_err(e(table))?;
    let n = cols.len();
    let rows = st.query_map([], |r| (0..n).map(|k| r.get::<_, Value>(k)).collect::<rusqlite::Result<Vec<_>>>()).map_err(e(table))?;
    rows.collect::<rusqlite::Result<Vec<_>>>().map_err(e(table))
}

fn insert_sql(table: &str, cols: &[String], or: &str) -> String {
    let list = cols.iter().map(|x| format!("\"{x}\"")).collect::<Vec<_>>().join(",");
    format!("INSERT {or} INTO {table}({list}) VALUES({})", vec!["?"; cols.len()].join(","))
}

fn key_of(cols: &[String], row: &[Value], key: &[&str]) -> String {
    let mut s = String::new();
    for k in key {
        match cols.iter().position(|c| c == k).map(|i| &row[i]) {
            Some(Value::Integer(v)) => s.push_str(&v.to_string()),
            Some(Value::Real(v)) => s.push_str(&v.to_string()),
            Some(Value::Text(v)) => s.push_str(v),
            Some(Value::Blob(v)) => s.push_str(&format!("{v:?}")),
            _ => {}
        }
        s.push('\u{1}');
    }
    s
}

fn text(v: &Value) -> Option<&str> {
    match v {
        Value::Text(s) => Some(s),
        _ => None,
    }
}

fn int(v: &Value) -> Option<i64> {
    match v {
        Value::Integer(i) => Some(*i),
        _ => None,
    }
}

/// The folders of this computer, as they can appear inside a stored text (plain, and as written inside JSON).
struct LocalFolders(Vec<String>);

impl LocalFolders {
    fn new(dirs: &[Option<&Path>]) -> LocalFolders {
        let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from);
        let mut v: Vec<String> = vec![];
        for d in dirs.iter().copied().chain([home.as_deref()]).flatten() {
            let s = d.to_string_lossy().trim_end_matches(['/', '\\']).to_string();
            if s.len() < 5 {
                continue;
            }
            let escaped = s.replace('\\', "\\\\");
            if escaped != s {
                v.push(escaped);
            }
            v.push(s);
        }
        // the longest first, so a folder inside the home folder is replaced as a whole
        v.sort_by_key(|s| std::cmp::Reverse(s.len()));
        LocalFolders(v)
    }

    /// Recorded results and notes can quote a path of this computer (an error message, say): it is taken out.
    fn scrub(&self, v: Value) -> Value {
        match v {
            Value::Text(mut s) => {
                for d in &self.0 {
                    if s.contains(d.as_str()) {
                        s = s.replace(d.as_str(), "(folder)");
                    }
                }
                Value::Text(s)
            }
            other => other,
        }
    }
}

/// Settings that hold something about one computer are cleaned before they leave it.
fn clean_setting(k: &str, v: &str) -> String {
    let Ok(mut j) = serde_json::from_str::<serde_json::Value>(v) else { return v.to_string() };
    match k {
        // the vault folder is a path on this computer
        "vault.settings" => j["path"] = serde_json::Value::String(String::new()),
        // "configured" means the secret link is saved in this computer's secure storage
        "notify.settings" => {
            for c in ["discord", "webhook"] {
                if j[c].is_object() {
                    j[c]["configured"] = serde_json::Value::Bool(false);
                }
            }
        }
        _ => return v.to_string(),
    }
    j.to_string()
}

fn vault_walk(dir: &Path, rel: &str, out: &mut Vec<(String, PathBuf)>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for ent in rd.flatten() {
        let name = ent.file_name().to_string_lossy().to_string();
        if name.starts_with('.') || name.ends_with(".ctnew") || name.ends_with(".tmp") {
            continue;
        }
        let r = if rel.is_empty() { name.clone() } else { format!("{rel}/{name}") };
        // links are not followed: only real files and folders inside the bot's own folder
        match ent.file_type() {
            Ok(t) if t.is_dir() => vault_walk(&ent.path(), &r, out),
            Ok(t) if t.is_file() && name.to_ascii_lowercase().ends_with(".md") => out.push((r, ent.path())),
            _ => {}
        }
    }
}

/// A note's path inside the brain must be a plain relative path on every system.
fn safe_rel(rel: &str) -> bool {
    !rel.is_empty()
        && rel.to_ascii_lowercase().ends_with(".md")
        && rel.split('/').all(|p| !p.is_empty() && p != "." && p != ".." && !p.contains(['\\', ':', '<', '>', '"', '|', '?', '*', '\0']))
}

/// Write the brain to `dest`. `pattern_memory` is the stock memory file, `vault` the connected Obsidian vault folder (only the bot's
/// own "Claude Trader" folder inside it is taken).
pub fn export(db: &Db, pattern_memory: &Path, vault: Option<&Path>, dest: &Path, opts: ExportOpts, now: i64, app_version: &str) -> Result<Summary, String> {
    let dir = dest.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    if !dir.is_dir() {
        return Err("That folder does not exist.".into());
    }
    let tmp = dest.with_extension("ctbrain.tmp");
    let _ = std::fs::remove_file(&tmp);
    let built = build(db, pattern_memory, vault, &tmp, opts, now, app_version);
    if let Err(err) = built {
        let _ = std::fs::remove_file(&tmp);
        return Err(err);
    }
    let _ = std::fs::remove_file(dest);
    std::fs::rename(&tmp, dest).map_err(|x| crate::datadir::io_msg(dest, &x))?;
    inspect(dest)
}

fn build(db: &Db, pattern_memory: &Path, vault: Option<&Path>, tmp: &Path, opts: ExportOpts, now: i64, app_version: &str) -> Result<(), String> {
    let mut out = Connection::open(tmp).map_err(e("create the file"))?;
    let tx = out.transaction().map_err(e("write the file"))?;
    tx.execute_batch("CREATE TABLE brain_meta(k TEXT PRIMARY KEY, v TEXT NOT NULL); CREATE TABLE brain_vault(rel TEXT PRIMARY KEY, content BLOB NOT NULL);").map_err(e("write the file"))?;
    let mut included: Vec<String> = vec![];
    let local = LocalFolders::new(&[pattern_memory.parent(), vault]);
    db.with_conn(|c| -> Result<(), String> {
        // one read transaction: the trades and the rows that point at them are from the same moment
        let snap = c.unchecked_transaction().map_err(e("read the database"))?;
        let have = tables_of(&snap)?;
        for s in TABLES {
            let Some(sql) = have.get(s.table) else { continue };
            tx.execute_batch(sql).map_err(e(s.table))?;
            let cols = columns(&snap, s.table);
            let mut ins = tx.prepare(&insert_sql(s.table, &cols, "OR IGNORE")).map_err(e(s.table))?;
            let only = match s.pos_col {
                // rows about a position that is still open stay here
                Some(p) => Some(format!("{p} IN (SELECT id FROM positions WHERE state NOT IN ('BUYING','OPEN','SELLING'))")),
                None => s.closed_only.map(str::to_string),
            };
            for row in read_rows(&snap, s.table, &cols, only.as_deref())? {
                let row: Vec<Value> = row.into_iter().map(|v| local.scrub(v)).collect();
                ins.execute(params_from_iter(row.iter())).map_err(e(s.table))?;
            }
            included.push(s.table.to_string());
        }
        let Some(kv_sql) = have.get("kv") else { return Ok(()) };
        tx.execute_batch(kv_sql).map_err(e("kv"))?;
        let mut st = snap.prepare("SELECT k, v FROM kv").map_err(e("kv"))?;
        let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))).map_err(e("kv"))?;
        for (k, v) in rows.flatten() {
            if kv_travels(&k) {
                tx.execute("INSERT INTO kv(k,v) VALUES(?,?)", params![k, v.map(|v| local.scrub(Value::Text(clean_setting(&k, &v))))]).map_err(e("kv"))?;
            }
        }
        included.push("kv".into());
        Ok(())
    })?;
    if pattern_memory.is_file() {
        let pm = Connection::open(pattern_memory).map_err(e("open the pattern memory"))?;
        let have = tables_of(&pm)?;
        let big = if opts.pattern_memory { PM_BIG } else { &[] };
        for (t, _) in PM_ALWAYS.iter().chain(big) {
            let Some(sql) = have.get(*t) else { continue };
            let name = format!("pm_{t}");
            tx.execute_batch(&sql.replacen(t, &name, 1)).map_err(e(t))?;
            let cols = columns(&pm, t);
            let mut ins = tx.prepare(&insert_sql(&name, &cols, "OR IGNORE")).map_err(e(t))?;
            // one row at a time: the price history can be large
            let list = cols.iter().map(|x| format!("\"{x}\"")).collect::<Vec<_>>().join(",");
            let mut st = pm.prepare(&format!("SELECT {list} FROM {t}")).map_err(e(t))?;
            let mut rows = st.query([]).map_err(e(t))?;
            while let Some(r) = rows.next().map_err(e(t))? {
                let vals = (0..cols.len()).map(|k| r.get::<_, Value>(k)).collect::<rusqlite::Result<Vec<_>>>().map_err(e(t))?;
                ins.execute(params_from_iter(vals.iter())).map_err(e(t))?;
            }
        }
    }
    if let (true, Some(v)) = (opts.vault, vault) {
        let mut files = vec![];
        vault_walk(&v.join(crate::vault::FOLDER), "", &mut files);
        for (rel, path) in files {
            if !safe_rel(&rel) {
                continue;
            }
            let data = std::fs::read(&path).map_err(|x| crate::datadir::io_msg(&path, &x))?;
            tx.execute("INSERT OR REPLACE INTO brain_vault(rel,content) VALUES(?,?)", params![rel, data]).map_err(e("vault note"))?;
        }
    }
    for (k, v) in [
        ("format", FORMAT.to_string()),
        ("schema", SCHEMA_VERSION.to_string()),
        ("appVersion", app_version.to_string()),
        ("os", std::env::consts::OS.to_string()),
        ("createdMs", now.to_string()),
        ("tables", included.join(",")),
        ("patternMemory", (opts.pattern_memory as u8).to_string()),
    ] {
        tx.execute("INSERT INTO brain_meta(k,v) VALUES(?,?)", params![k, v]).map_err(e("write the file"))?;
    }
    tx.commit().map_err(e("write the file"))
}

fn meta(c: &Connection, k: &str) -> Option<String> {
    c.query_row("SELECT v FROM brain_meta WHERE k=?", [k], |r| r.get(0)).optional().ok().flatten()
}

fn count(c: &Connection, table: &str) -> i64 {
    c.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0)).unwrap_or(0)
}

/// What is in a brain file, without changing anything. Refuses files this version cannot read.
pub fn inspect(file: &Path) -> Result<Summary, String> {
    let not_brain = "That file is not a Claude Trader brain export.";
    if !file.is_file() {
        return Err("That file does not exist.".into());
    }
    let c = Connection::open_with_flags(file, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(|_| not_brain.to_string())?;
    let format: i64 = meta(&c, "format").and_then(|v| v.parse().ok()).ok_or(not_brain)?;
    let schema: i64 = meta(&c, "schema").and_then(|v| v.parse().ok()).ok_or(not_brain)?;
    if format > FORMAT || schema > SCHEMA_VERSION {
        return Err("This export was made by a newer version of the app. Update the app on this computer first.".into());
    }
    let ok: String = c.query_row("PRAGMA quick_check", [], |r| r.get(0)).map_err(|_| "The file is damaged.".to_string())?;
    if ok != "ok" {
        return Err("The file is damaged. Export it again.".into());
    }
    let mut by: Vec<Count> = vec![];
    let mut add = |label: &str, n: i64| match by.iter_mut().find(|x| x.label == label) {
        Some(x) => x.count += n,
        None => by.push(Count { label: label.into(), count: n }),
    };
    for s in TABLES {
        add(s.label, count(&c, s.table));
    }
    add("Replay trades", count(&c, "pm_trade_log"));
    add("Settings and learned values", count(&c, "kv"));
    add("Stored price history days", count(&c, "pm_bars"));
    add("Obsidian notes", count(&c, "brain_vault"));
    Ok(Summary {
        file: file.to_string_lossy().to_string(),
        format,
        schema,
        app_version: meta(&c, "appVersion").unwrap_or_default(),
        os: meta(&c, "os").unwrap_or_default(),
        created_ms: meta(&c, "createdMs").and_then(|v| v.parse().ok()).unwrap_or(0),
        items: by.into_iter().filter(|x| x.count > 0).collect(),
        pattern_memory: meta(&c, "patternMemory").as_deref() == Some("1"),
        vault_files: count(&c, "brain_vault"),
        bytes: std::fs::metadata(file).map(|m| m.len()).unwrap_or(0),
    })
}

/// Crypto positions that are open here (an import is refused while there are any).
pub fn open_positions(db: &Db) -> i64 {
    db.with_conn(|c| c.query_row("SELECT COUNT(*) FROM positions WHERE state IN ('BUYING','OPEN','SELLING')", [], |r| r.get(0)).unwrap_or(0))
}

struct TempCopy(PathBuf);
impl Drop for TempCopy {
    fn drop(&mut self) {
        for suffix in ["", "-wal", "-shm"] {
            let mut p = self.0.clone().into_os_string();
            p.push(suffix);
            let _ = std::fs::remove_file(PathBuf::from(p));
        }
    }
}

/// Bring a brain file into this computer's data. The engine must be stopped. `vault` is where the notes go (the connected vault, or a
/// folder inside the data folder when none is connected).
pub fn import(db: &Db, data_root: &Path, vault: &Path, file: &Path, mode: Mode, now: i64) -> Result<ImportReport, String> {
    let info = inspect(file)?;
    if open_positions(db) > 0 {
        return Err("Close the open paper positions first, then import.".into());
    }
    let mut report = ImportReport::default();
    // 1. a copy of the file is brought up to this version's database layout, exactly like an old database of ours
    let tmp = TempCopy(data_root.join("brain-import.tmp"));
    let _ = std::fs::remove_file(&tmp.0);
    std::fs::copy(file, &tmp.0).map_err(|x| crate::datadir::io_msg(&tmp.0, &x))?;
    drop(Db::open(&tmp.0.to_string_lossy())?);
    let src = Connection::open(&tmp.0).map_err(e("open the file"))?;
    let listed: HashSet<String> = meta(&src, "tables").unwrap_or_default().split(',').map(str::to_string).collect();
    // 2. a backup of what is here now
    let backups = data_root.join("backups");
    std::fs::create_dir_all(&backups).map_err(|x| crate::datadir::io_msg(&backups, &x))?;
    let backup = backups.join(format!("before-import-{now}.db"));
    db.with_conn(|c| c.execute("VACUUM INTO ?", [backup.to_string_lossy().to_string()]).map(|_| ())).map_err(e("back up the database"))?;
    report.backup = backup.to_string_lossy().to_string();
    // 3. the database, all or nothing
    db.with_conn(|c| -> Result<(), String> {
        let tx = c.unchecked_transaction().map_err(e("write the database"))?;
        import_tables(&tx, &src, &listed, mode, &mut report)?;
        tx.commit().map_err(e("write the database"))
    })?;
    // 4. the pattern memory, then the notes
    import_pattern_memory(data_root, &src, &info, mode, &mut report)?;
    import_vault(vault, &src, mode, &mut report)?;
    Ok(report)
}

fn bump(r: &mut ImportReport, label: &str, n: i64) {
    if n == 0 {
        return;
    }
    match r.added.iter_mut().find(|x| x.label == label) {
        Some(x) => x.count += n,
        None => r.added.push(Count { label: label.into(), count: n }),
    }
}

fn import_tables(tx: &Connection, src: &Connection, listed: &HashSet<String>, mode: Mode, report: &mut ImportReport) -> Result<(), String> {
    let theirs = tables_of(src)?;
    let mine = tables_of(tx)?;
    // old position and stock trade numbers to the numbers they have here
    let mut pos_ids: HashMap<i64, i64> = HashMap::new();
    let mut stock_ids: HashMap<i64, i64> = HashMap::new();
    for s in TABLES {
        if !listed.contains(s.table) {
            continue;
        }
        let Some(sql) = theirs.get(s.table) else { continue };
        if !mine.contains_key(s.table) {
            // a table this computer has not created yet (its part of the app has not run here)
            tx.execute_batch(sql).map_err(e(s.table))?;
        }
        if mode == Mode::Replace {
            let w = s.closed_only.map(|w| format!(" WHERE {w}")).unwrap_or_default();
            tx.execute(&format!("DELETE FROM {}{w}", s.table), []).map_err(e(s.table))?;
        }
        let here = columns(tx, s.table);
        let cols: Vec<String> = columns(src, s.table).into_iter().filter(|c| here.contains(c)).collect();
        let id_at = cols.iter().position(|c| c == "id");
        let has_auto_id = id_at.is_some() && !s.key.contains(&"id");
        let data_cols: Vec<String> = cols.iter().filter(|c| !(has_auto_id && *c == "id")).cloned().collect();
        let mut existing: HashMap<String, i64> = HashMap::new();
        {
            let sel = if has_auto_id { cols.clone() } else { data_cols.clone() };
            for row in read_rows(tx, s.table, &sel, None)? {
                let id = if has_auto_id { row[id_at.unwrap_or(0)].clone() } else { Value::Null };
                existing.insert(key_of(&sel, &row, s.key), int(&id).unwrap_or(0));
            }
        }
        let mut ins = tx.prepare(&insert_sql(s.table, &data_cols, "OR IGNORE")).map_err(e(s.table))?;
        let mut added = 0i64;
        for mut row in read_rows(src, s.table, &cols, None)? {
            let old_id = id_at.and_then(|i| int(&row[i]));
            if let Some(p) = s.pos_col {
                let Some(i) = cols.iter().position(|c| c == p) else { continue };
                let Some(new) = int(&row[i]).and_then(|v| pos_ids.get(&v)) else { continue };
                row[i] = Value::Integer(*new);
            }
            if s.table == "stock_twins" {
                if let Some(i) = cols.iter().position(|c| c == "parent") {
                    if let Some(v) = int(&row[i]) {
                        let Some(new) = stock_ids.get(&v) else { continue };
                        row[i] = Value::Integer(*new);
                    }
                }
            }
            if s.table == "xf_signals" {
                if let Some(i) = cols.iter().position(|c| c == "trade_id") {
                    let new = int(&row[i]).and_then(|v| pos_ids.get(&v)).copied().unwrap_or(0);
                    row[i] = Value::Integer(new);
                }
            }
            let key = key_of(&cols, &row, s.key);
            let new_id = match existing.get(&key) {
                Some(id) => {
                    report.already_here += 1;
                    // a creator blacklisted on either computer stays blacklisted
                    if s.table == "creators" {
                        let get = |n: &str| cols.iter().position(|c| c == n).map(|i| row[i].clone()).unwrap_or(Value::Null);
                        if int(&get("blacklisted")) == Some(1) {
                            tx.execute("UPDATE creators SET blacklisted=1, reason=?, ts=? WHERE wallet=? AND blacklisted=0", params![get("reason"), get("ts"), get("wallet")]).map_err(e(s.table))?;
                        }
                    }
                    *id
                }
                None => {
                    let vals = cols.iter().zip(row.iter()).filter(|(c, _)| !(has_auto_id && *c == "id")).map(|(_, v)| v);
                    let n = ins.execute(params_from_iter(vals)).map_err(e(s.table))?;
                    if n == 0 {
                        report.already_here += 1;
                        continue;
                    }
                    added += 1;
                    let id = tx.last_insert_rowid();
                    existing.insert(key, id);
                    id
                }
            };
            if let Some(old) = old_id {
                match s.table {
                    "positions" => {
                        pos_ids.insert(old, new_id);
                    }
                    "stock_trades" => {
                        stock_ids.insert(old, new_id);
                    }
                    _ => {}
                }
            }
        }
        bump(report, s.label, added);
    }
    // settings and learned values: the file's value wins
    if listed.contains("kv") {
        // stock cash belongs to this computer's open stock trades, if it has any
        let open_stock = count(tx, "stock_trades WHERE state='open'") > 0;
        if mode == Mode::Replace {
            let keys: Vec<String> = read_rows(tx, "kv", &["k".into()], None)?.iter().filter_map(|r| text(&r[0]).map(str::to_string)).filter(|k| kv_travels(k)).collect();
            for k in keys {
                if !matches!(k.as_str(), "vault.settings" | "notify.settings") && !(open_stock && k == "stocks.cash") {
                    tx.execute("DELETE FROM kv WHERE k=?", [k]).map_err(e("kv"))?;
                }
            }
        }
        for r in read_rows(src, "kv", &["k".into(), "v".into()], None)? {
            let (Some(k), Some(v)) = (text(&r[0]), text(&r[1])) else { continue };
            // the allow list is checked again: a file that was edited cannot set anything else (such as a pairing token)
            if !kv_travels(k) || (open_stock && k == "stocks.cash") {
                continue;
            }
            let mine: Option<String> = tx.query_row("SELECT v FROM kv WHERE k=?", [k], |r| r.get(0)).optional().map_err(e("kv"))?.flatten();
            let (mut k, mut v) = (k.to_string(), v.to_string());
            if let Some(n) = k.strip_prefix("entry_real:") {
                let Some(new) = n.parse::<i64>().ok().and_then(|n| pos_ids.get(&n)) else { continue };
                k = format!("entry_real:{new}");
            }
            match k.as_str() {
                // this computer's vault folder stays; only which notes are written travels
                "vault.settings" => v = keep_local(&v, mine.as_deref(), &[&["path"]]),
                "notify.settings" => v = keep_local(&v, mine.as_deref(), &[&["discord", "configured"], &["webhook", "configured"]]),
                _ => {}
            }
            tx.execute("INSERT INTO kv(k,v) VALUES(?,?) ON CONFLICT(k) DO UPDATE SET v=excluded.v", params![k, v]).map_err(e("kv"))?;
            report.settings += 1;
        }
    }
    Ok(())
}

/// The file's value with the named fields taken from this computer's value.
fn keep_local(theirs: &str, mine: Option<&str>, fields: &[&[&str]]) -> String {
    let Ok(mut t) = serde_json::from_str::<serde_json::Value>(theirs) else { return theirs.to_string() };
    let m: serde_json::Value = mine.and_then(|m| serde_json::from_str(m).ok()).unwrap_or_default();
    for path in fields {
        let ptr = format!("/{}", path.join("/"));
        if let (Some(slot), Some(v)) = (t.pointer_mut(&ptr), m.pointer(&ptr)) {
            *slot = v.clone();
        }
    }
    t.to_string()
}

fn import_pattern_memory(data_root: &Path, src: &Connection, info: &Summary, mode: Mode, report: &mut ImportReport) -> Result<(), String> {
    let theirs = tables_of(src)?;
    if !theirs.keys().any(|t| t.starts_with("pm_")) {
        return Ok(());
    }
    let path = data_root.join(crate::stocks::store::FILE);
    drop(crate::stocks::store::MemStore::open(&path.to_string_lossy())?);
    let pm = Connection::open(&path).map_err(e("open the pattern memory"))?;
    let tx = pm.unchecked_transaction().map_err(e("write the pattern memory"))?;
    let big = if info.pattern_memory { PM_BIG } else { &[] };
    for (t, key) in PM_ALWAYS.iter().chain(big) {
        let name = format!("pm_{t}");
        if !theirs.contains_key(&name) {
            continue;
        }
        if mode == Mode::Replace {
            tx.execute(&format!("DELETE FROM {t}"), []).map_err(e(t))?;
        }
        let here = columns(&tx, t);
        let cols: Vec<String> = columns(src, &name).into_iter().filter(|c| here.contains(c) && c != "id").collect();
        // the replay log has a running number instead of a key, so it is compared by what the trade was
        let mut existing: HashSet<String> = if *t == "trade_log" { read_rows(&tx, t, &cols, None)?.iter().map(|r| key_of(&cols, r, key)).collect() } else { HashSet::new() };
        let mut ins = tx.prepare(&insert_sql(t, &cols, "OR IGNORE")).map_err(e(t))?;
        let list = cols.iter().map(|x| format!("\"{x}\"")).collect::<Vec<_>>().join(",");
        let mut st = src.prepare(&format!("SELECT {list} FROM {name}")).map_err(e(t))?;
        let mut rows = st.query([]).map_err(e(t))?;
        let mut added = 0i64;
        while let Some(r) = rows.next().map_err(e(t))? {
            let vals = (0..cols.len()).map(|k| r.get::<_, Value>(k)).collect::<rusqlite::Result<Vec<_>>>().map_err(e(t))?;
            if *t == "trade_log" && !existing.insert(key_of(&cols, &vals, key)) {
                report.already_here += 1;
                continue;
            }
            let n = ins.execute(params_from_iter(vals.iter())).map_err(e(t))? as i64;
            added += n;
            report.already_here += 1 - n;
        }
        bump(report, match *t { "trade_log" => "Replay trades", "bars" => "Stored price history days", "scen" => "Stored pattern days", _ => "Pattern memory details" }, added);
    }
    tx.commit().map_err(e("write the pattern memory"))
}

fn import_vault(vault: &Path, src: &Connection, mode: Mode, report: &mut ImportReport) -> Result<(), String> {
    let notes = read_rows(src, "brain_vault", &["rel".into(), "content".into()], None)?;
    if notes.is_empty() {
        return Ok(());
    }
    let root = vault.join(crate::vault::FOLDER);
    let mut kept = 0;
    for n in notes {
        let (Some(rel), Value::Blob(data)) = (text(&n[0]), &n[1]) else { continue };
        if !safe_rel(rel) {
            continue;
        }
        let path = rel.split('/').fold(root.clone(), |p, part| p.join(part));
        match std::fs::read(&path) {
            Ok(old) if &old == data => continue,
            Ok(_) if mode == Mode::Merge => {
                kept += 1;
                continue;
            }
            _ => {}
        }
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d).map_err(|x| crate::datadir::io_msg(d, &x))?;
        }
        std::fs::write(&path, data).map_err(|x| crate::datadir::io_msg(&path, &x))?;
        report.vault_files += 1;
    }
    report.vault_folder = root.to_string_lossy().to_string();
    if kept > 0 {
        report.notes.push(format!("{kept} note(s) that differ were left as they are on this computer."));
    }
    Ok(())
}

/// Where the notes of an import go: the connected vault, else a folder inside the data folder.
pub fn import_vault_dir(db: &Db, data_root: &Path) -> PathBuf {
    let v = crate::vault::VaultSettings::load(db);
    let p = PathBuf::from(v.path.trim());
    if v.connected() && p.is_dir() {
        p
    } else {
        data_root.join("imported-vault")
    }
}

/// The connected vault, when there is one.
pub fn connected_vault(db: &Db) -> Option<PathBuf> {
    let v = crate::vault::VaultSettings::load(db);
    let p = PathBuf::from(v.path.trim());
    (v.connected() && p.is_dir()).then_some(p)
}

/// Counts of the last report, by label (tests).
pub fn added_map(r: &ImportReport) -> BTreeMap<String, i64> {
    r.added.iter().map(|c| (c.label.clone(), c.count)).collect()
}

#[cfg(test)]
mod tests;
