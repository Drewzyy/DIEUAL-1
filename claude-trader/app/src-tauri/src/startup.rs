//! Things the desktop app does for the Chrome side: start Chrome, keep the computer awake. Windows and macOS.

use engine::startup::{find_chrome, StartupSettings};
use std::sync::Mutex;

/// Start Chrome with the pages the user chose. Falls back to the default browser when Chrome is not found.
/// Returns a short plain sentence for the Settings screen.
pub fn open_browser(s: &StartupSettings) -> String {
    let urls = s.launch_urls();
    if let Some(chrome) = find_chrome() {
        // macOS: ask the system to open the Chrome app (it joins a running Chrome instead of fighting it)
        #[cfg(target_os = "macos")]
        {
            let _ = &chrome;
            let mut cmd = std::process::Command::new("open");
            cmd.arg("-a").arg("Google Chrome");
            if !urls.is_empty() {
                cmd.arg("--args").args(&urls);
            }
            return match cmd.spawn() {
                Ok(_) => "Chrome is starting.".into(),
                Err(e) => format!("Could not start Chrome: {e}"),
            };
        }
        #[cfg(not(target_os = "macos"))]
        let mut cmd = std::process::Command::new(&chrome);
        #[cfg(not(target_os = "macos"))]
        {
            cmd.args(&urls);
            return match cmd.spawn() {
                Ok(_) => "Chrome is starting.".into(),
                Err(e) => format!("Could not start Chrome: {e}"),
            };
        }
    }
    // no Chrome found: the default browser opens the first page (the extension only works in Chrome)
    let url = urls.first().cloned().unwrap_or_else(|| "https://pump.fun/".into());
    #[cfg(windows)]
    let r = std::process::Command::new("rundll32").arg("url.dll,FileProtocolHandler").arg(&url).spawn();
    #[cfg(target_os = "macos")]
    let r = std::process::Command::new("open").arg(&url).spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let r = std::process::Command::new("xdg-open").arg(&url).spawn();
    match r {
        Ok(_) => "Chrome was not found, so your default browser is opening. The extension needs Chrome.".into(),
        Err(e) => format!("Could not open a browser: {e}"),
    }
}

/// Open a folder in File Explorer (Windows) or Finder (macOS) (only folders the app itself names).
pub fn show_folder(path: &std::path::Path) -> Result<(), String> {
    #[cfg(windows)]
    let r = std::process::Command::new("explorer.exe").arg(path).spawn();
    #[cfg(target_os = "macos")]
    let r = std::process::Command::new("open").arg(path).spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let r = std::process::Command::new("xdg-open").arg(path).spawn();
    r.map(|_| ()).map_err(|e| format!("Could not open the folder: {e}"))
}

/// Holds the "stay awake" request until `rx` fires (or its sender is dropped). One small thread per request.
#[cfg(windows)]
fn hold_awake(rx: std::sync::mpsc::Receiver<()>) {
    const ES_CONTINUOUS: u32 = 0x8000_0000;
    const ES_SYSTEM_REQUIRED: u32 = 0x0000_0001;
    extern "system" {
        fn SetThreadExecutionState(flags: u32) -> u32;
    }
    // SetThreadExecutionState belongs to the calling thread, which is why this runs on its own thread
    unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED) };
    let _ = rx.recv();
    unsafe { SetThreadExecutionState(ES_CONTINUOUS) };
}

/// macOS: `caffeinate -i` stops idle sleep (the screen may still turn off). `-w <pid>` makes it quit by itself when
/// the app exits, even if the app is killed, so it can never be left running.
#[cfg(target_os = "macos")]
fn hold_awake(rx: std::sync::mpsc::Receiver<()>) {
    let child = std::process::Command::new("caffeinate").arg("-i").arg("-w").arg(std::process::id().to_string()).spawn();
    let _ = rx.recv();
    if let Ok(mut c) = child {
        let _ = c.kill();
        let _ = c.wait();
    }
}

/// Other systems: nothing to hold.
#[cfg(not(any(windows, target_os = "macos")))]
fn hold_awake(rx: std::sync::mpsc::Receiver<()>) {
    let _ = rx.recv();
}

/// Keeps the computer from sleeping while the bot runs (Windows: SetThreadExecutionState, macOS: caffeinate).
/// A small thread holds it until told to stop (or until the app exits, which also releases it).
#[derive(Default)]
pub struct KeepAwake {
    stop: Mutex<Option<std::sync::mpsc::Sender<()>>>,
}

impl KeepAwake {
    pub fn set(&self, on: bool) {
        let mut g = self.stop.lock().unwrap();
        if on && g.is_none() {
            let (tx, rx) = std::sync::mpsc::channel::<()>();
            std::thread::spawn(move || hold_awake(rx));
            *g = Some(tx);
        } else if !on {
            if let Some(tx) = g.take() {
                let _ = tx.send(());
            }
        }
    }
    #[allow(dead_code)]
    pub fn is_on(&self) -> bool {
        self.stop.lock().unwrap().is_some()
    }
}

impl Drop for KeepAwake {
    fn drop(&mut self) {
        self.set(false);
    }
}
