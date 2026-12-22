use engine::engine::{effective_config, run as run_engine, EngineOpts};
use engine::secrets::{ConnTest, KeyStatus, KeyStore};
use engine::update::{BuildInfo, UpdateCheck};
use engine::{hub::Hub, Config};
use std::sync::Arc;
use tauri::{Emitter, Manager};
use tauri_plugin_autostart::ManagerExt;

mod brain;
mod startup;
mod storage;
mod uistate;
use engine::datadir::{self, DataLayout};
use startup::KeepAwake;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

const DEFAULT_CONFIG: &str = include_str!("../../../config.json");

/// Where this app keeps everything: one data root (see `engine::datadir`). The only file outside it is the small
/// pointer in `config_dir` that says where the root is.
pub struct AppPaths {
    pub db: String,
    /// The data root (same as `layout.root()`).
    pub dir: std::path::PathBuf,
    pub layout: DataLayout,
    /// The default data root (the app data folder).
    pub default_root: std::path::PathBuf,
    /// Where the pointer file lives (the default app config folder).
    pub config_dir: std::path::PathBuf,
    pub warning: Option<String>,
    first: AtomicBool,
}

impl AppPaths {
    pub fn first_run(&self) -> bool {
        self.first.load(Ordering::SeqCst)
    }
    pub fn set_first_run(&self, v: bool) {
        self.first.store(v, Ordering::SeqCst)
    }
}

/// The running engine: a stop signal and its task, so the data folder can be moved while nothing writes.
#[derive(Default)]
pub struct EngineCtl {
    stop: Mutex<Option<tokio::sync::watch::Sender<bool>>>,
    task: Mutex<Option<tauri::async_runtime::JoinHandle<()>>>,
}

impl EngineCtl {
    /// Tell the engine to stop and wait (at most 30 s) until its task has ended.
    pub async fn stop_and_wait(&self) {
        let tx = self.stop.lock().unwrap().take();
        if let Some(tx) = tx {
            let _ = tx.send(true);
        }
        let h = self.task.lock().unwrap().take();
        if let Some(h) = h {
            let _ = tokio::time::timeout(std::time::Duration::from_secs(30), h).await;
        }
    }
}

/// Start the engine on the current data root.
pub fn start_engine(handle: &tauri::AppHandle) -> Result<(), String> {
    let paths = handle.state::<AppPaths>();
    let hub = handle.state::<Arc<Hub>>().inner().clone();
    let cfg = Config::from_json(DEFAULT_CONFIG)?;
    // every path (logs, recordings, key file) comes from the data root through the database path
    let opts = EngineOpts::new(cfg, &paths.db);
    // the Helius key saved in secure storage (the HELIUS_API_KEY / CT_RPC_URL environment values still override it)
    let mut opts = opts.with_saved_key();
    opts.bridge_addr = Some(format!("127.0.0.1:{}", engine::bridge::DEFAULT_PORT));
    let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
    let task = tauri::async_runtime::spawn(async move {
        if let Err(e) = run_engine(opts, hub, stop_rx).await {
            eprintln!("engine stopped: {e}");
        }
    });
    let ctl = handle.state::<EngineCtl>();
    *ctl.stop.lock().unwrap() = Some(stop_tx);
    *ctl.task.lock().unwrap() = Some(task);
    Ok(())
}

fn store(p: &AppPaths) -> KeyStore {
    KeyStore::system(p.dir.clone())
}

/// Returns the strategy config as JSON: shipped values, the paper fill choice saved in Settings, and applied learning changes.
#[tauri::command]
fn get_config(paths: tauri::State<AppPaths>) -> Result<serde_json::Value, String> {
    let c = Config::from_json(DEFAULT_CONFIG)?;
    // on the very first launch nothing may be created before the person has chosen the data folder
    let c = match if paths.first_run() { Err("first run".to_string()) } else { engine::db::Db::open(&paths.db) } {
        Ok(db) => effective_config(&c, &Arc::new(db)),
        Err(_) => c,
    };
    serde_json::to_value(c).map_err(|e| e.to_string())
}

/// Kill switch: stop all trading and sell every open position. Same code path as live mode will use.
#[tauri::command]
fn kill_switch(hub: tauri::State<Arc<Hub>>) -> String {
    hub.command("kill")
}

/// Separate explicit step that lets trading start again after a kill.
#[tauri::command]
fn resume_trading(hub: tauri::State<Arc<Hub>>) -> String {
    hub.command("resume")
}

// ---------------------------------------------------------------- Helius key (the key never comes back to the page)

#[tauri::command]
fn helius_status(paths: tauri::State<AppPaths>) -> KeyStatus {
    store(&paths).status()
}

#[tauri::command]
fn save_helius_key(key: String, paths: tauri::State<AppPaths>, hub: tauri::State<Arc<Hub>>) -> Result<KeyStatus, String> {
    let s = store(&paths);
    let where_ = s.save(&key)?;
    hub.log(format!("settings: Helius key saved in {where_}"));
    hub.command("reload-rpc");
    Ok(s.status())
}

#[tauri::command]
fn remove_helius_key(paths: tauri::State<AppPaths>, hub: tauri::State<Arc<Hub>>) -> Result<KeyStatus, String> {
    let s = store(&paths);
    s.remove()?;
    hub.log("settings: Helius key removed".to_string());
    hub.command("reload-rpc");
    Ok(s.status())
}

/// Test the key typed in the box, or the saved one when `key` is empty.
#[tauri::command]
async fn test_helius_key(key: Option<String>, paths: tauri::State<'_, AppPaths>) -> Result<ConnTest, String> {
    let k = match key.filter(|k| !k.trim().is_empty()) {
        Some(k) => k,
        None => store(&paths).effective_key().ok_or("No key saved yet.")?,
    };
    Ok(engine::secrets::test_helius(&k).await)
}

// ---------------------------------------------------------------- stocks keys (paper only; the keys never come back to the page)

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct StockKeys {
    #[serde(flatten)]
    keys: engine::stocks::secrets::KeyStatus,
    sec_email: String,
}

fn stock_keys(sec: &engine::stocks::secrets::StockSecrets, paths: &AppPaths) -> StockKeys {
    let sec_email = open_db(paths).ok().and_then(|d| d.kv_get(engine::stocks::EMAIL_KEY)).unwrap_or_default();
    StockKeys { keys: sec.status(), sec_email }
}

#[tauri::command]
fn stocks_key_status(sec: tauri::State<Arc<engine::stocks::secrets::StockSecrets>>, paths: tauri::State<AppPaths>) -> StockKeys {
    stock_keys(&sec, &paths)
}

#[tauri::command]
fn stocks_save_alpaca_keys(key_id: String, secret: String, sec: tauri::State<Arc<engine::stocks::secrets::StockSecrets>>, paths: tauri::State<AppPaths>, hub: tauri::State<Arc<Hub>>) -> Result<StockKeys, String> {
    sec.save_alpaca(&key_id, &secret)?;
    hub.log("settings: Alpaca paper keys saved".to_string());
    hub.command("stocks-reload");
    Ok(stock_keys(&sec, &paths))
}

#[tauri::command]
fn stocks_remove_alpaca_keys(sec: tauri::State<Arc<engine::stocks::secrets::StockSecrets>>, paths: tauri::State<AppPaths>, hub: tauri::State<Arc<Hub>>) -> StockKeys {
    sec.remove_alpaca();
    hub.log("settings: Alpaca paper keys removed".to_string());
    hub.command("stocks-reload");
    stock_keys(&sec, &paths)
}

#[tauri::command]
fn stocks_save_finnhub_key(key: String, sec: tauri::State<Arc<engine::stocks::secrets::StockSecrets>>, paths: tauri::State<AppPaths>, hub: tauri::State<Arc<Hub>>) -> Result<StockKeys, String> {
    sec.save_finnhub(&key)?;
    hub.log("settings: Finnhub key saved".to_string());
    hub.command("stocks-reload");
    Ok(stock_keys(&sec, &paths))
}

#[tauri::command]
fn stocks_remove_finnhub_key(sec: tauri::State<Arc<engine::stocks::secrets::StockSecrets>>, paths: tauri::State<AppPaths>, hub: tauri::State<Arc<Hub>>) -> StockKeys {
    sec.remove_finnhub();
    hub.command("stocks-reload");
    stock_keys(&sec, &paths)
}

#[tauri::command]
fn stocks_save_sec_email(email: String, sec: tauri::State<Arc<engine::stocks::secrets::StockSecrets>>, paths: tauri::State<AppPaths>, hub: tauri::State<Arc<Hub>>) -> Result<StockKeys, String> {
    let e = engine::stocks::secrets::validate_email(&email)?;
    open_db(&paths)?.kv_set(engine::stocks::EMAIL_KEY, &e);
    hub.command("stocks-reload");
    Ok(stock_keys(&sec, &paths))
}

/// Read the paper account and the clock with the saved keys. Changes nothing.
#[tauri::command]
async fn stocks_test_alpaca(sec: tauri::State<'_, Arc<engine::stocks::secrets::StockSecrets>>) -> Result<engine::stocks::alpaca::ConnTest, String> {
    let (k, s) = sec.alpaca().ok_or("Save the Key ID and the Secret first.")?;
    let c = engine::stocks::alpaca::Client::new(Arc::new(engine::stocks::http::Real), &k, &s);
    Ok(engine::stocks::alpaca::test_connection(&c).await)
}

#[tauri::command]
async fn stocks_test_finnhub(sec: tauri::State<'_, Arc<engine::stocks::secrets::StockSecrets>>) -> Result<String, String> {
    let k = sec.get(engine::stocks::secrets::FINNHUB_KEY).ok_or("Save the Finnhub key first.")?;
    engine::stocks::finnhub::Finnhub::new(Arc::new(engine::stocks::http::Real), &k).test().await
}

// ---------------------------------------------------------------- updates and links

/// The app version is the one in tauri.conf.json (CI sets it to 0.1.<run number> for every build).
#[tauri::command]
fn build_info(app: tauri::AppHandle) -> BuildInfo {
    let mut b = engine::update::build_info();
    b.version = app.package_info().version.to_string();
    b
}

/// Step before installing an update: stop new entries and sell open paper positions through the normal exit path
/// (NOT the kill switch: nothing persistent is set). Waits up to 2 minutes; returns how many are still open.
#[tauri::command]
async fn prepare_update(hub: tauri::State<'_, Arc<Hub>>) -> Result<u32, String> {
    hub.command("update-close");
    for _ in 0..120 {
        let n: u32 = hub.command("open-count").parse().unwrap_or(0);
        if n == 0 {
            return Ok(0);
        }
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    }
    Ok(hub.command("open-count").parse().unwrap_or(0))
}

/// The update was cancelled or failed: trading carries on.
#[tauri::command]
fn cancel_update(hub: tauri::State<Arc<Hub>>) -> String {
    hub.command("update-close-cancel")
}

// ---------------------------------------------------------------- Obsidian vault connector

// ---------------------------------------------------------------- outgoing connectors (Discord, generic webhook)
// Secrets go to the OS secure storage and never come back to the page: the page only gets masked hints.

fn conn_of(name: &str) -> Result<engine::notify::Conn, String> {
    engine::notify::Conn::parse(name).ok_or_else(|| "Unknown connector.".to_string())
}

fn is_paper() -> bool {
    Config::from_json(DEFAULT_CONFIG).map(|c| c.mode == engine::config::Mode::Paper).unwrap_or(true)
}

#[tauri::command]
fn notify_status(paths: tauri::State<AppPaths>, sec: tauri::State<Arc<engine::notify::ConnSecrets>>) -> Result<Vec<engine::notify::ConnStatus>, String> {
    let db = open_db(&paths)?;
    let now = engine::rpc::now_ms();
    Ok(engine::notify::Conn::ALL.iter().map(|c| engine::notify::status(&db, &sec, *c, now)).collect())
}

#[tauri::command]
fn notify_save(conn: String, fields: std::collections::BTreeMap<String, String>, paths: tauri::State<AppPaths>, sec: tauri::State<Arc<engine::notify::ConnSecrets>>, hub: tauri::State<Arc<Hub>>) -> Result<engine::notify::ConnStatus, String> {
    let c = conn_of(&conn)?;
    let db = open_db(&paths)?;
    engine::notify::save(&db, &sec, c, &fields)?;
    hub.log(format!("settings: {} connector saved", c.name()));
    Ok(engine::notify::status(&db, &sec, c, engine::rpc::now_ms()))
}

#[tauri::command]
fn notify_remove(conn: String, paths: tauri::State<AppPaths>, sec: tauri::State<Arc<engine::notify::ConnSecrets>>, hub: tauri::State<Arc<Hub>>) -> Result<engine::notify::ConnStatus, String> {
    let c = conn_of(&conn)?;
    let db = open_db(&paths)?;
    engine::notify::remove(&db, &sec, c);
    hub.log(format!("settings: {} connector removed", c.name()));
    Ok(engine::notify::status(&db, &sec, c, engine::rpc::now_ms()))
}

#[tauri::command]
fn notify_set_events(conn: String, events: engine::notify::Events, paths: tauri::State<AppPaths>, sec: tauri::State<Arc<engine::notify::ConnSecrets>>) -> Result<engine::notify::ConnStatus, String> {
    let c = conn_of(&conn)?;
    let db = open_db(&paths)?;
    engine::notify::set_events(&db, c, events);
    Ok(engine::notify::status(&db, &sec, c, engine::rpc::now_ms()))
}

#[tauri::command]
async fn notify_test(conn: String, paths: tauri::State<'_, AppPaths>, sec: tauri::State<'_, Arc<engine::notify::ConnSecrets>>) -> Result<String, String> {
    let c = conn_of(&conn)?;
    let db = open_db(&paths)?;
    engine::notify::send_test(&db, &sec, c, is_paper(), &engine::notify::HttpTransport, 1.0).await
}

#[tauri::command]
fn vault_status(paths: tauri::State<AppPaths>) -> Result<engine::vault::VaultStatus, String> {
    Ok(engine::vault::status(&open_db(&paths)?))
}

#[tauri::command]
fn vault_connect(path: String, paths: tauri::State<AppPaths>, hub: tauri::State<Arc<Hub>>) -> Result<engine::vault::VaultStatus, String> {
    let st = engine::vault::connect(&open_db(&paths)?, &path)?;
    hub.log("settings: Obsidian vault connected".to_string());
    Ok(st)
}

#[tauri::command]
fn vault_disconnect(paths: tauri::State<AppPaths>, hub: tauri::State<Arc<Hub>>) -> Result<engine::vault::VaultStatus, String> {
    hub.log("settings: Obsidian vault disconnected".to_string());
    Ok(engine::vault::disconnect(&open_db(&paths)?))
}

#[tauri::command]
fn vault_set_toggles(settings: engine::vault::VaultSettings, paths: tauri::State<AppPaths>) -> Result<engine::vault::VaultStatus, String> {
    Ok(engine::vault::set_toggles(&open_db(&paths)?, &settings))
}

#[tauri::command]
fn vault_test(paths: tauri::State<AppPaths>) -> Result<engine::vault::VaultTest, String> {
    Ok(engine::vault::test(&open_db(&paths)?, engine::rpc::now_ms()))
}

#[tauri::command]
async fn vault_backfill(paths: tauri::State<'_, AppPaths>) -> Result<engine::vault::BackfillResult, String> {
    let db_path = paths.db.clone();
    tauri::async_runtime::spawn_blocking(move || engine::vault::backfill(&engine::db::Db::open(&db_path)?)).await.map_err(|e| e.to_string())?
}

#[tauri::command]
async fn check_for_updates() -> Result<UpdateCheck, String> {
    engine::update::check_for_updates().await
}

/// Open a web page in the user's browser. http and https only.
#[tauri::command]
fn open_link(url: String) -> Result<(), String> {
    // the one non-web link: Memory.md in the vault, built by the engine as obsidian://open?path=<percent-encoded path>
    let memory = url.strip_prefix("obsidian://open?path=").map(|p| !p.is_empty() && p.bytes().all(|c| c.is_ascii_alphanumeric() || b"%._~-".contains(&c))).unwrap_or(false);
    if !memory && !engine::update::is_safe_web_link(&url) {
        return Err("That is not a normal web link.".into());
    }
    #[cfg(windows)]
    let r = std::process::Command::new("rundll32").arg("url.dll,FileProtocolHandler").arg(&url).spawn();
    #[cfg(target_os = "macos")]
    let r = std::process::Command::new("open").arg(&url).spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let r = std::process::Command::new("xdg-open").arg(&url).spawn();
    r.map(|_| ()).map_err(|e| format!("Could not open the browser: {e}"))
}

// ---------------------------------------------------------------- settings and learning

/// `{"preset":"harsh"}` or the five numbers. Takes effect on the next trade, no restart.
#[tauri::command]
fn set_paper_fill(values: String, hub: tauri::State<Arc<Hub>>) -> String {
    hub.command(&format!("set-paper-fill:{values}"))
}

/// The "Same trade, different exits" table of the Strategy Lab (JSON).
#[tauri::command]
fn twins_table(hub: tauri::State<Arc<Hub>>) -> String {
    hub.command("twins-table")
}

/// Paper only: take every trade it can (no daily loss or trade limits). `on` or `off`.
#[tauri::command]
fn set_paper_max_learning(value: String, hub: tauri::State<Arc<Hub>>) -> String {
    hub.command(&format!("set-paper-max-learning:{value}"))
}

/// `on`, `off` or `off-confirmed` (live mode needs the confirmed form to turn it off).
#[tauri::command]
fn set_daily_loss(value: String, hub: tauri::State<Arc<Hub>>) -> String {
    hub.command(&format!("set-daily-loss:{value}"))
}

/// Raw feed recording: what is on disk and the settings (JSON text).
#[tauri::command]
fn recorder_status(hub: tauri::State<Arc<Hub>>) -> String {
    hub.command("recorder-status")
}

/// Trade feed mode and its data cost (JSON text).
#[tauri::command]
fn feed_mode(hub: tauri::State<Arc<Hub>>) -> String {
    hub.command("feed-mode")
}

/// "Watch all pump.fun trades" on (one program-wide subscription) or off (one per watched coin). Takes effect at once.
#[tauri::command]
fn set_feed_mode(all: bool, hub: tauri::State<Arc<Hub>>) -> String {
    hub.command(if all { "set-feed-mode:all" } else { "set-feed-mode:curve" })
}

/// `{"enabled":true,"retentionDays":14,"maxMegabytes":2000}`. Takes effect at once.
#[tauri::command]
fn set_recorder(values: String, hub: tauri::State<Arc<Hub>>) -> String {
    hub.command(&format!("set-recorder:{values}"))
}

/// `undo-change:ID` or `approve-change:ID`.
#[tauri::command]
fn learning_command(cmd: String, hub: tauri::State<Arc<Hub>>) -> String {
    hub.command(&cmd)
}

// ---------------------------------------------------------------- Chrome extension and startup

pub(crate) fn open_db(paths: &AppPaths) -> Result<engine::db::Db, String> {
    if paths.first_run() {
        return Err("Choose where to keep the data first.".into());
    }
    engine::db::Db::open(&paths.db)
}

/// New one-time pairing code, shown once in the app. Valid 10 minutes, works once.
#[tauri::command]
fn ext_pair_start(paths: tauri::State<AppPaths>) -> Result<String, String> {
    engine::bridge::new_pair_code(&open_db(&paths)?)
}

#[tauri::command]
fn ext_unpair(paths: tauri::State<AppPaths>) -> Result<(), String> {
    engine::bridge::unpair(&open_db(&paths)?);
    Ok(())
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct StartupView {
    #[serde(flatten)]
    settings: engine::startup::StartupSettings,
    autostart: bool,
    chrome_found: bool,
    extension_id: &'static str,
    /// The stable folder to load in Chrome (falls back to the bundled one if it could not be written).
    extension_folder: String,
    /// Version of the files in that folder.
    extension_version: String,
    /// The folder inside the install directory (do NOT load this one: it changes with every update).
    extension_bundled_folder: String,
}

fn extension_folder(app: &tauri::AppHandle) -> std::path::PathBuf {
    // installed app: bundled next to the program. Development: the folder in the source tree.
    if let Ok(r) = app.path().resource_dir() {
        let p = r.join("extension");
        if p.join("manifest.json").is_file() {
            return p;
        }
    }
    std::path::PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../extension"))
}

#[tauri::command]
fn get_startup(app: tauri::AppHandle, paths: tauri::State<AppPaths>) -> Result<StartupView, String> {
    let settings = engine::startup::StartupSettings::load(&open_db(&paths)?);
    Ok(StartupView {
        settings,
        autostart: app.autolaunch().is_enabled().unwrap_or(false),
        chrome_found: engine::startup::find_chrome().is_some(),
        extension_id: engine::bridge::EXTENSION_ID,
        extension_folder: shown_extension_folder(&app, &paths).to_string_lossy().to_string(),
        extension_version: engine::extinstall::manifest_version(&shown_extension_folder(&app, &paths)).unwrap_or_default(),
        extension_bundled_folder: extension_folder(&app).to_string_lossy().to_string(),
    })
}

/// The stable folder when it holds the extension, else the bundled one (so the button always opens something real).
fn shown_extension_folder(app: &tauri::AppHandle, paths: &AppPaths) -> std::path::PathBuf {
    if paths.layout.extension().join("manifest.json").is_file() {
        paths.layout.extension()
    } else {
        extension_folder(app)
    }
}

#[tauri::command]
fn set_startup(settings: engine::startup::StartupSettings, paths: tauri::State<AppPaths>, awake: tauri::State<KeepAwake>) -> Result<(), String> {
    settings.save(&open_db(&paths)?);
    awake.set(settings.keep_awake);
    Ok(())
}

#[tauri::command]
fn set_autostart(on: bool, app: tauri::AppHandle) -> Result<bool, String> {
    let m = app.autolaunch();
    if on { m.enable() } else { m.disable() }.map_err(|e| format!("Could not change this: {e}"))?;
    m.is_enabled().map_err(|e| e.to_string())
}

#[tauri::command]
fn open_chrome_now(paths: tauri::State<AppPaths>) -> Result<String, String> {
    Ok(startup::open_browser(&engine::startup::StartupSettings::load(&open_db(&paths)?)))
}

#[tauri::command]
fn open_extension_folder(app: tauri::AppHandle, paths: tauri::State<AppPaths>) -> Result<(), String> {
    startup::show_folder(&shown_extension_folder(&app, &paths))
}

/// "Test connection": a ping that goes to the extension and back (JSON text: ok, latencyMs, extVersion or error).
#[tauri::command]
async fn ext_test(hub: tauri::State<'_, Arc<Hub>>) -> Result<String, String> {
    let hub = hub.inner().clone();
    tauri::async_runtime::spawn_blocking(move || hub.command("ext-test")).await.map_err(|e| e.to_string())
}

/// "Open missing pages": the extension opens what the bot needs (reusing tabs) and reports the checklist back.
#[tauri::command]
fn ext_open_pages(hub: tauri::State<Arc<Hub>>) -> String {
    hub.command("ext-open-pages")
}

/// "Close all bot tabs": the extension closes only the tabs it opened itself.
#[tauri::command]
fn ext_close_tabs(hub: tauri::State<Arc<Hub>>) -> String {
    hub.command("ext-close-tabs")
}

// ---------------------------------------------------------------- X Monitor settings (on/off, pause, pacing)

#[tauri::command]
fn get_xmon_settings(paths: tauri::State<AppPaths>) -> Result<engine::xmon::XSettings, String> {
    Ok(engine::xmon::XSettings::load(&open_db(&paths)?, &engine::config::XPacing::default()))
}

/// Saved in SQLite; the engine and the extension pick it up within a couple of seconds. Hard floors are checked here.
#[tauri::command]
fn set_xmon_settings(settings: engine::xmon::XSettings, paths: tauri::State<AppPaths>) -> Result<(), String> {
    settings.save(&open_db(&paths)?)
}

// ---------------------------------------------------------------- dashboard layout (kept in SQLite, not in the window's storage)

/// Everything the hub remembers (latest state plus recent events). The page asks for it on start and whenever the window
/// comes back, because while the window was hidden most live events were not sent to it (low power).
#[tauri::command]
fn get_snapshot(hub: tauri::State<Arc<Hub>>) -> Vec<engine::events::EngineEvent> {
    hub.snapshot()
}

/// The page reports whether it is visible and whether "Low power when hidden" is on. Never affects the engine.
#[tauri::command]
fn set_ui_state(visible: bool, low_power: bool, ui: tauri::State<Arc<uistate::UiState>>) {
    ui.set_page(visible, low_power);
}

#[tauri::command]
fn get_dashboard_layout(paths: tauri::State<AppPaths>) -> Result<Option<String>, String> {
    Ok(engine::startup::layout_get(&open_db(&paths)?))
}

#[tauri::command]
fn set_dashboard_layout(json: String, paths: tauri::State<AppPaths>) -> Result<(), String> {
    engine::startup::layout_set(&open_db(&paths)?, &json)
}

/// Everything that needs the data folder: the Chrome extension copy, startup choices and the engine.
/// Called at start, or after the first-run question was answered with the default folder.
pub(crate) fn boot(handle: &tauri::AppHandle) {
    let paths = handle.state::<AppPaths>();
    let hub = handle.state::<Arc<Hub>>().inner().clone();
    let db_path = paths.db.clone();
    let ext_dir = paths.layout.extension();
    // Put the bundled extension files in the stable folder (only when the version differs), and tell the bridge what is on disk.
    // Chrome loads the extension from there, so a reload picks up the new files without any manual copying.
    let ext_note = match engine::extinstall::sync(&extension_folder(handle), &ext_dir) {
        Ok(r) => {
            if let Ok(db) = engine::db::Db::open(&db_path) {
                // the folder differs from the one Chrome was told about: the data folder moved, so Chrome must load it again
                let before = engine::extinstall::InstallInfo::load(&db);
                if datadir::extension_moved(&before.folder, &ext_dir) {
                    db.kv_set(storage::EXT_NOTICE_KEY, "1");
                }
                engine::extinstall::InstallInfo { app_version: handle.package_info().version.to_string(), disk_version: r.to.clone(), folder: ext_dir.to_string_lossy().to_string() }.save(&db);
            }
            if r.skipped { format!("extension files are current (v{})", r.to) } else { format!("extension files updated to v{} in {} ({} file(s))", r.to, ext_dir.display(), r.copied.len()) }
        }
        Err(e) => format!("could not write the extension folder: {e}"),
    };
    {
        // "update installed": the version differs from the one at the last start (sent once the engine is up)
        let (db3, ver) = (db_path.clone(), handle.package_info().version.to_string());
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_secs(8)).await;
            if let Ok(db) = engine::db::Db::open(&db3) {
                engine::notify::on_app_start(&db, &ver, engine::rpc::now_ms());
            }
        });
    }
    hub.log(format!("startup: {ext_note}"));
    hub.log(format!("storage: data folder is {}", paths.layout.root().display()));
    // startup choices: keep the PC awake, and start Chrome (unless the extension is already connected, which means Chrome is open)
    if let Ok(db) = engine::db::Db::open(&db_path) {
        let st = engine::startup::StartupSettings::load(&db);
        handle.state::<KeepAwake>().set(st.keep_awake);
        if st.open_chrome {
            let hub3 = hub.clone();
            let db3 = db_path.clone();
            tauri::async_runtime::spawn(async move {
                // give an already running Chrome 4 seconds to connect its extension; if it does, Chrome is open and nothing is started
                tokio::time::sleep(std::time::Duration::from_secs(4)).await;
                let up = hub3.snapshot().iter().any(|e| matches!(e, engine::EngineEvent::Extension { connected: true, .. }));
                if !up {
                    if let Ok(db) = engine::db::Db::open(&db3) {
                        let msg = startup::open_browser(&engine::startup::StartupSettings::load(&db));
                        hub3.log(format!("startup: {msg}"));
                    }
                }
            });
        }
    }
    if let Err(e) = start_engine(handle) {
        hub.log(format!("engine: could not start: {e}"));
    }
}

pub fn run() {
    let builder = tauri::Builder::default()
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_autostart::init(tauri_plugin_autostart::MacosLauncher::LaunchAgent, Some(vec![])))
        .manage(KeepAwake::default())
        .invoke_handler(tauri::generate_handler![
            get_config,
            kill_switch,
            resume_trading,
            helius_status,
            save_helius_key,
            remove_helius_key,
            test_helius_key,
            stocks_key_status,
            stocks_save_alpaca_keys,
            stocks_remove_alpaca_keys,
            stocks_save_finnhub_key,
            stocks_remove_finnhub_key,
            stocks_save_sec_email,
            stocks_test_alpaca,
            stocks_test_finnhub,
            build_info,
            check_for_updates,
            prepare_update,
            cancel_update,
            notify_status,
            notify_save,
            notify_remove,
            notify_set_events,
            notify_test,
            vault_status,
            vault_connect,
            vault_disconnect,
            vault_set_toggles,
            vault_test,
            vault_backfill,
            open_link,
            set_paper_fill,
            set_daily_loss,
            set_paper_max_learning,
            twins_table,
            recorder_status,
            set_recorder,
            feed_mode,
            set_feed_mode,
            learning_command,
            ext_pair_start,
            ext_unpair,
            get_startup,
            set_startup,
            set_autostart,
            open_chrome_now,
            open_extension_folder,
            ext_test,
            ext_open_pages,
            ext_close_tabs,
            get_xmon_settings,
            set_xmon_settings,
            get_dashboard_layout,
            get_snapshot,
            set_ui_state,
            set_dashboard_layout,
            storage::get_storage,
            storage::storage_check,
            storage::storage_show_folder,
            storage::storage_ack_extension,
            storage::storage_move,
            storage::storage_first_run,
            storage::storage_delete_old,
            storage::storage_keep_old,
            brain::brain_export,
            brain::brain_check,
            brain::brain_import
        ])
        .setup(|app| {
            let handle = app.handle().clone();
            // ONE data root for everything the app writes (see engine::datadir). The default is the app data folder; the
            // person can choose another (D:) on first run or in Settings > Storage. A tiny pointer in the default
            // config folder says where it is.
            let default_root = app.path().app_data_dir().ok().filter(|d| std::fs::create_dir_all(d).is_ok()).unwrap_or_else(|| std::path::PathBuf::from("."));
            let config_dir = app.path().app_config_dir().ok().filter(|d| std::fs::create_dir_all(d).is_ok()).unwrap_or_else(|| default_root.clone());
            let r = datadir::resolve(&default_root, &config_dir);
            let layout = r.layout.clone();
            let db_path = layout.db().to_string_lossy().to_string();
            // the very first launch asks before anything is created in the data folder
            if !r.first_run {
                let _ = std::fs::create_dir_all(layout.root());
                // a boot cache from an earlier first run is no longer needed
                if !datadir::same_path(&default_root, layout.root()) {
                    let _ = std::fs::remove_dir_all(default_root.join("webview-boot"));
                }
            }
            app.manage(AppPaths { db: db_path, dir: layout.root().to_path_buf(), layout: layout.clone(), default_root: default_root.clone(), config_dir, warning: r.warning.clone(), first: AtomicBool::new(r.first_run) });
            app.manage(EngineCtl::default());
            app.manage(Arc::new(engine::notify::ConnSecrets::system(layout.secrets())));
            app.manage(Arc::new(engine::stocks::secrets::StockSecrets::system(layout.secrets())));
            let hub = Hub::new();
            app.manage(hub.clone());
            let ui = Arc::new(uistate::UiState::default());
            app.manage(ui.clone());
            let mut rx = hub.subscribe();
            let h2 = handle.clone();
            let ui_emit = ui.clone();
            tauri::async_runtime::spawn(async move {
                loop {
                    match rx.recv().await {
                        Ok(e) => {
                            // low power: while the window is hidden only the events that matter go to the page
                            if ui_emit.allow(&e) {
                                let _ = h2.emit("engine-event", e);
                            }
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(_) => break,
                    }
                }
            });
            if let Some(w) = &r.warning {
                hub.log(format!("storage: {w}"));
            }
            // The window is made here (tauri.conf.json has create:false) so its WebView2 cache lives under the data root.
            let wcfg = app.config().app.windows.first().cloned().ok_or("no window in tauri.conf.json")?;
            let wdir = storage::webview_dir(&layout, &default_root, r.first_run);
            let _ = std::fs::create_dir_all(&wdir);
            let win = tauri::WebviewWindowBuilder::from_config(app, &wcfg)?.data_directory(wdir).build()?;
            {
                // minimized or hidden window: the page is told, so it can stop its own timers and redraws
                let w2 = win.clone();
                let h3 = handle.clone();
                win.on_window_event(move |ev| {
                    if matches!(ev, tauri::WindowEvent::Focused(_) | tauri::WindowEvent::Resized(_)) {
                        let hidden = w2.is_minimized().unwrap_or(false) || !w2.is_visible().unwrap_or(true);
                        if ui.set_win_hidden(hidden) {
                            let _ = h3.emit("ui-active", !hidden);
                        }
                    }
                });
            }
            if !r.first_run {
                boot(&handle);
            }
            Ok(())
        })
        ;
    #[cfg(desktop)]
    let builder = builder.plugin(tauri_plugin_updater::Builder::new().build());
    let app = builder
        .build(tauri::generate_context!())
        .expect("error while building Claude Trader");
    app.run(|handle, event| {
        if let tauri::RunEvent::Exit = event {
            handle.state::<KeepAwake>().set(false); // let Windows sleep again
        }
    });
}
