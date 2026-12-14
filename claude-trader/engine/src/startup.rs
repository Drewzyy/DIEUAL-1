//! "Startup and browser" settings and the Chrome finder. Plain data and pure functions so they can be tested anywhere.
//! The app (Tauri side) does the actual launching; the Chrome extension reads the same settings over the local bridge.

use crate::db::Db;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

const KEY: &str = "startup.settings";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Pages {
    /// pump.fun home page (where the coins appear)
    pub pump_fun_home: bool,
    /// The Dexscreener chart of each coin the bot holds, opened when it is bought
    pub dexscreener_held: bool,
}

impl Default for Pages {
    fn default() -> Self {
        Pages { pump_fun_home: true, dexscreener_held: true }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct StartupSettings {
    pub open_chrome: bool,
    pub pages: Pages,
    /// Close a coin's Dexscreener tab (one the extension opened) when its position closes.
    pub close_tab_on_close: bool,
    pub keep_awake: bool,
    /// Close tabs the extension opened once nothing uses them (the X tab and optional pages). Never the user's own tabs.
    pub close_idle_tabs: bool,
    /// Minutes without an X job before the X reader's tab is closed (it reopens on the next job).
    pub x_tab_idle_min: u32,
    /// Minutes before an unused optional page the extension opened (like pump.fun home) is closed.
    pub page_idle_min: u32,
}

impl Default for StartupSettings {
    fn default() -> Self {
        StartupSettings { open_chrome: true, pages: Pages::default(), close_tab_on_close: true, keep_awake: true, close_idle_tabs: true, x_tab_idle_min: 3, page_idle_min: 10 }
    }
}

impl StartupSettings {
    pub fn load(db: &Db) -> StartupSettings {
        db.kv_get(KEY).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
    }
    pub fn save(&self, db: &Db) {
        db.kv_set(KEY, &serde_json::to_string(self).unwrap_or_default());
    }
    /// Pages the app opens in Chrome at launch: none. The bot does not read the pump.fun tab (new coins come from its own
    /// feed), and a tab opened here would not be the extension's, so it could never close it. The extension opens the pages
    /// it needs itself, when it needs them.
    pub fn launch_urls(&self) -> Vec<String> {
        vec![]
    }
}

/// Where chrome.exe normally lives on Windows. `env` looks up an environment variable.
pub fn chrome_candidates(env: &dyn Fn(&str) -> Option<String>) -> Vec<PathBuf> {
    let mut out = vec![];
    for var in ["ProgramFiles", "ProgramFiles(x86)", "LocalAppData"] {
        if let Some(base) = env(var).filter(|s| !s.is_empty()) {
            let mut p = PathBuf::from(base);
            p.push("Google");
            p.push("Chrome");
            p.push("Application");
            p.push("chrome.exe");
            out.push(p);
        }
    }
    // last-resort literal paths when the variables are missing
    for lit in [r"C:\Program Files\Google\Chrome\Application\chrome.exe", r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe"] {
        let p = PathBuf::from(lit);
        if !out.contains(&p) {
            out.push(p);
        }
    }
    out
}

/// First candidate that exists. `None` means "use the default browser instead".
pub fn pick_chrome(candidates: &[PathBuf], exists: &dyn Fn(&PathBuf) -> bool) -> Option<PathBuf> {
    candidates.iter().find(|p| exists(p)).cloned()
}

/// Chrome on this computer (Windows paths; on Linux or macOS a few usual names, for development only).
pub fn find_chrome() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        pick_chrome(&chrome_candidates(&|k| std::env::var(k).ok()), &|p| p.is_file())
    }
    #[cfg(target_os = "macos")]
    {
        let mut apps = vec![PathBuf::from("/Applications")];
        if let Some(h) = std::env::var_os("HOME") {
            apps.push(PathBuf::from(h).join("Applications"));
        }
        apps.into_iter().map(|d| d.join("Google Chrome.app/Contents/MacOS/Google Chrome")).find(|p| p.is_file())
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let dirs = std::env::var("PATH").unwrap_or_default();
        for name in ["google-chrome", "google-chrome-stable", "chromium", "chromium-browser"] {
            for d in dirs.split(':') {
                let p = PathBuf::from(d).join(name);
                if p.is_file() {
                    return Some(p);
                }
            }
        }
        None
    }
}

const LAYOUT_KEY: &str = "ui.dashboardLayout";
const LAYOUT_MAX: usize = 16 * 1024;

/// Dashboard layout (widget order, width, hidden), saved as JSON text from the app window. Display only: it never touches trading.
pub fn layout_get(db: &Db) -> Option<String> {
    db.kv_get(LAYOUT_KEY)
}

pub fn layout_set(db: &Db, json: &str) -> Result<(), String> {
    if json.len() > LAYOUT_MAX {
        return Err("The layout is too large to save.".into());
    }
    serde_json::from_str::<serde_json::Value>(json).map_err(|_| "The layout is not valid JSON.".to_string())?;
    db.kv_set(LAYOUT_KEY, json);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dashboard_layout_round_trips_and_rejects_junk() {
        let db = Db::open(":memory:").unwrap();
        assert_eq!(layout_get(&db), None);
        layout_set(&db, r#"{"v":1,"items":[]}"#).unwrap();
        assert_eq!(layout_get(&db).as_deref(), Some(r#"{"v":1,"items":[]}"#));
        assert!(layout_set(&db, "{oops").is_err());
        assert!(layout_set(&db, &format!("\"{}\"", "x".repeat(20_000))).is_err());
        assert_eq!(layout_get(&db).as_deref(), Some(r#"{"v":1,"items":[]}"#));
    }

    #[test]
    fn defaults_open_chrome_close_unused_bot_tabs_and_open_no_launch_pages() {
        let s = StartupSettings::default();
        assert!(s.open_chrome && s.pages.pump_fun_home && s.pages.dexscreener_held && s.keep_awake);
        assert!(s.close_tab_on_close && s.close_idle_tabs);
        assert_eq!((s.x_tab_idle_min, s.page_idle_min), (3, 10));
        assert!(s.launch_urls().is_empty(), "the app opens no tab it cannot close");
        // an old saved value without the new fields gets the new defaults
        let old: StartupSettings = serde_json::from_str(r#"{"openChrome":true,"closeTabOnClose":false}"#).unwrap();
        assert!(!old.close_tab_on_close && old.close_idle_tabs && old.x_tab_idle_min == 3);
    }

    #[test]
    fn settings_round_trip_through_sqlite_and_partial_json_fills_defaults() {
        let db = Db::open(":memory:").unwrap();
        assert_eq!(StartupSettings::load(&db), StartupSettings::default());
        let mut s = StartupSettings::default();
        s.close_tab_on_close = true;
        s.pages.pump_fun_home = false;
        s.save(&db);
        assert_eq!(StartupSettings::load(&db), s);
        assert!(StartupSettings::load(&db).launch_urls().is_empty());
        let p: StartupSettings = serde_json::from_str(r#"{"closeTabOnClose":true}"#).unwrap();
        assert!(p.open_chrome && p.close_tab_on_close);
    }

    #[test]
    fn chrome_is_found_in_the_standard_windows_places_in_order() {
        let env = |k: &str| match k {
            "ProgramFiles" => Some(r"C:\Program Files".to_string()),
            "ProgramFiles(x86)" => Some(r"C:\Program Files (x86)".to_string()),
            "LocalAppData" => Some(r"C:\Users\me\AppData\Local".to_string()),
            _ => None,
        };
        let c = chrome_candidates(&env);
        assert!(c[0].to_string_lossy().contains("Program Files") && c[0].to_string_lossy().ends_with("chrome.exe"));
        assert!(c.iter().any(|p| p.to_string_lossy().contains("AppData")));
        // only the per-user install exists
        let only_user = |p: &PathBuf| p.to_string_lossy().contains("AppData");
        assert!(pick_chrome(&c, &only_user).unwrap().to_string_lossy().contains("AppData"));
        // nothing installed: caller falls back to the default browser
        assert!(pick_chrome(&c, &|_| false).is_none());
        // no env variables at all still gives the literal paths
        assert!(chrome_candidates(&|_| None).len() >= 2);
    }
}
