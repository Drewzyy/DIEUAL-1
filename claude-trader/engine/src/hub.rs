//! Event hub: engine -> UI. Keeps a short history so a UI that connects late (or reloads) gets a snapshot,
//! and serves the events over a local WebSocket (127.0.0.1 only) for browser mode.

use crate::events::{AgentId, EngineEvent};
use futures_util::{SinkExt, StreamExt};
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use tokio::net::TcpListener;
use tokio::sync::broadcast;
use tokio_tungstenite::tungstenite::Message;

const HISTORY: usize = 1500;

#[derive(Default)]
struct History {
    statuses: HashMap<AgentId, EngineEvent>,
    summary: Option<EngineEvent>,
    positions: Option<EngineEvent>,
    stats: Option<EngineEvent>,
    kill: Option<EngineEvent>,
    learning: Option<EngineEvent>,
    curriculum: Option<EngineEvent>,
    lab: Option<EngineEvent>,
    lanes: Option<EngineEvent>,
    skipped: Option<EngineEvent>,
    extension: Option<EngineEvent>,
    feed: Option<EngineEvent>,
    funnel: Option<EngineEvent>,
    xmon: Option<EngineEvent>,
    market: Option<EngineEvent>,
    flow: Option<EngineEvent>,
    stocks: Option<EngineEvent>,
    links: HashMap<String, EngineEvent>,
    events: VecDeque<EngineEvent>,
}

/// Per kind of "latest only" event: when it was last sent to the UI, and the newest one held back.
struct Throttle {
    last: HashMap<&'static str, std::time::Instant>,
    held: HashMap<&'static str, EngineEvent>,
    /// The equity series last sent per lane (an unchanged one is not sent again).
    equity: HashMap<String, Vec<[f64; 2]>>,
    pulses: (std::time::Instant, u32),
}

/// At most one event of a "latest only" kind goes to the UI per second, and at most this many pulses per second.
const MIN_GAP_MS: u128 = 1000;
const MAX_PULSES_PER_SEC: u32 = 8;

pub struct Hub {
    tx: broadcast::Sender<EngineEvent>,
    throttle: Mutex<Throttle>,
    /// Events handed to `emit` since the start (the Resource use line shows the rate).
    emitted: std::sync::atomic::AtomicU64,
    /// Events actually sent to the UI.
    sent: std::sync::atomic::AtomicU64,
    /// The last reading of the two counters, for the per-second rates.
    rate_mark: Mutex<(std::time::Instant, u64, u64)>,
    hist: Mutex<History>,
    logger: Mutex<Option<Arc<dyn Fn(&str) + Send + Sync>>>,
    commands: Mutex<Option<Arc<dyn Fn(&str) -> String + Send + Sync>>>,
    /// Commands that start with "ext-" (test the Chrome link, open the needed pages). Kept apart because one of them waits
    /// for the extension, and the main command handler must never be held up (the kill switch goes through it).
    ext_commands: Mutex<Option<Arc<dyn Fn(&str) -> String + Send + Sync>>>,
}

/// True for the origins of pages served from this machine: the desktop app (tauri) and the local dev server. The host must match
/// exactly (`http://localhost.evil.com` and `http://127.0.0.1.evil.com` are refused); a port is allowed.
pub fn origin_allowed(origin: &str) -> bool {
    if origin == "null" {
        return true; // file:// and sandboxed local pages
    }
    let Some((scheme, rest)) = origin.split_once("://") else { return false };
    if !matches!(scheme, "http" | "https" | "tauri") {
        return false;
    }
    let authority = rest.split('/').next().unwrap_or("");
    if authority.contains('@') {
        return false;
    }
    let host = if let Some(v6) = authority.strip_prefix('[') {
        // [::1]:1420
        match v6.split_once(']') {
            Some((h, tail)) if tail.is_empty() || tail.starts_with(':') => format!("[{h}]"),
            _ => return false,
        }
    } else {
        authority.split(':').next().unwrap_or("").to_string()
    };
    let port_ok = match authority.rsplit_once(':') {
        Some((_, p)) if !authority.ends_with(']') => p.parse::<u16>().is_ok(),
        _ => true,
    };
    port_ok && matches!(host.as_str(), "localhost" | "127.0.0.1" | "[::1]" | "tauri.localhost")
}

impl Hub {
    pub fn new() -> Arc<Hub> {
        let (tx, _) = broadcast::channel(4096);
        Arc::new(Hub { tx, throttle: Mutex::new(Throttle { last: HashMap::new(), held: HashMap::new(), equity: HashMap::new(), pulses: (std::time::Instant::now(), 0) }), emitted: Default::default(), sent: Default::default(), rate_mark: Mutex::new((std::time::Instant::now(), 0, 0)), hist: Mutex::new(History::default()), logger: Mutex::new(None), commands: Mutex::new(None), ext_commands: Mutex::new(None) })
    }

    pub fn set_logger(&self, f: Arc<dyn Fn(&str) + Send + Sync>) {
        *self.logger.lock().unwrap() = Some(f);
    }

    /// Control commands from the UI ("kill", "resume", "kill-state"). Returns a one-line answer.
    pub fn set_command_handler(&self, f: Arc<dyn Fn(&str) -> String + Send + Sync>) {
        *self.commands.lock().unwrap() = Some(f);
    }

    pub fn set_ext_handler(&self, f: Arc<dyn Fn(&str) -> String + Send + Sync>) {
        *self.ext_commands.lock().unwrap() = Some(f);
    }

    pub fn command(&self, cmd: &str) -> String {
        if cmd.starts_with("ext-") {
            let h = self.ext_commands.lock().unwrap().clone(); // the lock is not held while the command runs
            return match h {
                Some(f) => f(cmd),
                None => "The Chrome link is off in this run.".into(),
            };
        }
        match self.commands.lock().unwrap().as_ref() {
            Some(f) => f(cmd),
            None => "engine not ready".into(),
        }
    }

    /// Plain log line (reconnects, errors). Goes to the CLI's stdout; never contains keys (callers mask).
    pub fn log(&self, line: impl AsRef<str>) {
        if let Some(l) = self.logger.lock().unwrap().as_ref() {
            l(line.as_ref());
        }
    }

    pub fn emit(&self, e: EngineEvent) {
        {
            let mut h = self.hist.lock().unwrap();
            match &e {
                EngineEvent::Status(s) => {
                    h.statuses.insert(s.agent, e.clone());
                }
                EngineEvent::ShieldSummary { .. } => h.summary = Some(e.clone()),
                EngineEvent::Positions { .. } => h.positions = Some(e.clone()),
                EngineEvent::Stats { .. } => h.stats = Some(e.clone()),
                EngineEvent::Kill(_) => h.kill = Some(e.clone()),
                EngineEvent::Learning(_) => h.learning = Some(e.clone()),
                EngineEvent::Curriculum(_) => h.curriculum = Some(e.clone()),
                EngineEvent::Lab(_) => h.lab = Some(e.clone()),
                EngineEvent::Lanes(_) => h.lanes = Some(e.clone()),
                EngineEvent::Skipped { .. } => h.skipped = Some(e.clone()),
                EngineEvent::Extension { .. } => h.extension = Some(e.clone()),
                // sent every 2 s: only the latest is kept, so they never push real events out of the history
                EngineEvent::FeedHealth(_) => h.feed = Some(e.clone()),
                EngineEvent::Funnel(_) => h.funnel = Some(e.clone()),
                EngineEvent::XMonitor(_) => h.xmon = Some(e.clone()),
                EngineEvent::Market(_) => h.market = Some(e.clone()),
                EngineEvent::Flow(_) => h.flow = Some(e.clone()),
                EngineEvent::Stocks(_) => h.stocks = Some(e.clone()),
                EngineEvent::Links { mint, .. } => {
                    if h.links.len() > 600 {
                        h.links.clear();
                    }
                    h.links.insert(mint.clone(), e.clone());
                }
                EngineEvent::Pulse { .. } => {}
                _ => {
                    h.events.push_back(e.clone());
                    if h.events.len() > HISTORY {
                        h.events.pop_front();
                    }
                }
            }
        }
        self.emitted.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.send_throttled(e);
    }

    /// The kind of an event that only its newest copy matters for, or None.
    fn latest_kind(e: &EngineEvent) -> Option<&'static str> {
        Some(match e {
            EngineEvent::Stats { .. } => "stats",
            EngineEvent::Curriculum(_) => "curriculum",
            EngineEvent::Lanes(_) => "lanes",
            EngineEvent::FeedHealth(_) => "feed",
            EngineEvent::Funnel(_) => "funnel",
            EngineEvent::XMonitor(_) => "xmon",
            EngineEvent::Market(_) => "market",
            EngineEvent::Flow(_) => "flow",
            EngineEvent::Stocks(_) => "stocks",
            _ => return None,
        })
    }

    fn broadcast(&self, mut e: EngineEvent, th: &mut Throttle) {
        // charts as deltas: a lane's equity line that did not change since the last one sent is left out (the UI keeps what it had)
        if let EngineEvent::Stats { lanes, .. } = &mut e {
            for l in lanes.iter_mut() {
                if th.equity.get(&l.lane).map(|p| *p == l.equity).unwrap_or(false) {
                    l.equity.clear();
                    l.equity_same = true;
                } else {
                    th.equity.insert(l.lane.clone(), l.equity.clone());
                }
            }
        }
        self.sent.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let _ = self.tx.send(e);
    }

    fn send_throttled(&self, e: EngineEvent) {
        let mut th = self.throttle.lock().unwrap();
        if let EngineEvent::Pulse { .. } = &e {
            // a pulse is an animation: past the per-second budget it is dropped
            if th.pulses.0.elapsed().as_millis() >= 1000 {
                th.pulses = (std::time::Instant::now(), 0);
            }
            th.pulses.1 += 1;
            if th.pulses.1 > MAX_PULSES_PER_SEC {
                return;
            }
            drop(th);
            self.sent.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let _ = self.tx.send(e);
            return;
        }
        let Some(kind) = Self::latest_kind(&e) else {
            drop(th);
            self.sent.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let _ = self.tx.send(e);
            return;
        };
        let due = th.last.get(kind).map(|t| t.elapsed().as_millis() >= MIN_GAP_MS).unwrap_or(true);
        if due {
            th.last.insert(kind, std::time::Instant::now());
            th.held.remove(kind);
            self.broadcast(e, &mut th);
        } else {
            th.held.insert(kind, e); // coalesced: only the newest is kept and goes out at the next flush
        }
    }

    /// Send the held-back newest events whose second is up (called every second by the trader's ticker).
    pub fn flush_due(&self) {
        let mut th = self.throttle.lock().unwrap();
        let due: Vec<&'static str> = th.held.keys().copied().filter(|k| th.last.get(k).map(|t| t.elapsed().as_millis() >= MIN_GAP_MS).unwrap_or(true)).collect();
        for k in due {
            if let Some(e) = th.held.remove(k) {
                th.last.insert(k, std::time::Instant::now());
                self.broadcast(e, &mut th);
            }
        }
    }

    /// Events per second (handed to the hub, sent to the UI) since the previous call.
    pub fn rates(&self) -> (f64, f64) {
        let (e, s) = self.counts();
        let mut m = self.rate_mark.lock().unwrap();
        let dt = m.0.elapsed().as_secs_f64().max(0.001);
        let out = ((e - m.1) as f64 / dt, (s - m.2) as f64 / dt);
        *m = (std::time::Instant::now(), e, s);
        out
    }

    /// (events handed to the hub, events sent to the UI) since the start.
    pub fn counts(&self) -> (u64, u64) {
        (self.emitted.load(std::sync::atomic::Ordering::Relaxed), self.sent.load(std::sync::atomic::Ordering::Relaxed))
    }

    /// True while at least one listener (the app window, the browser UI, a connector) is attached.
    pub fn has_subscribers(&self) -> bool {
        self.tx.receiver_count() > 0
    }

    pub fn subscribe(&self) -> broadcast::Receiver<EngineEvent> {
        self.tx.subscribe()
    }

    /// Statuses + summary + recent events, oldest first.
    pub fn snapshot(&self) -> Vec<EngineEvent> {
        let h = self.hist.lock().unwrap();
        let mut out: Vec<EngineEvent> = h.statuses.values().cloned().collect();
        out.extend(h.events.iter().cloned());
        if let Some(s) = &h.summary {
            out.push(s.clone());
        }
        out.extend(h.positions.iter().cloned());
        out.extend(h.stats.iter().cloned());
        out.extend(h.kill.iter().cloned());
        out.extend(h.learning.iter().cloned());
        out.extend(h.curriculum.iter().cloned());
        out.extend(h.lab.iter().cloned());
        out.extend(h.lanes.iter().cloned());
        out.extend(h.skipped.iter().cloned());
        out.extend(h.extension.iter().cloned());
        out.extend(h.feed.iter().cloned());
        out.extend(h.funnel.iter().cloned());
        out.extend(h.xmon.iter().cloned());
        out.extend(h.market.iter().cloned());
        out.extend(h.flow.iter().cloned());
        out.extend(h.stocks.iter().cloned());
        out.extend(h.links.values().cloned());
        out
    }

    /// Serve events as JSON text frames on ws://addr. Each client first gets the snapshot.
    pub async fn serve(self: Arc<Self>, addr: &str) -> Result<std::net::SocketAddr, String> {
        let l = TcpListener::bind(addr).await.map_err(|e| format!("bind {addr}: {e}"))?;
        let local = l.local_addr().map_err(|e| e.to_string())?;
        tokio::spawn(async move {
            loop {
                let (sock, _) = match l.accept().await {
                    Ok(x) => x,
                    Err(e) => {
                        // EMFILE / ENOBUFS and friends persist for a while: back off instead of spinning a core
                        self.log(format!("ui socket accept failed: {e}"));
                        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                        continue;
                    }
                };
                let hub = self.clone();
                tokio::spawn(async move {
                    // only pages served from this machine may talk to the engine (the kill switch lives on this socket)
                    let check = |req: &tokio_tungstenite::tungstenite::handshake::server::Request, resp| {
                        let ok = match req.headers().get("origin").and_then(|v| v.to_str().ok()) {
                            None => true,
                            Some(o) => origin_allowed(o),
                        };
                        if ok { Ok(resp) } else { Err(tokio_tungstenite::tungstenite::http::Response::builder().status(403).body(None).unwrap()) }
                    };
                    let Ok(mut ws) = tokio_tungstenite::accept_hdr_async(sock, check).await else { return };
                    let mut rx = hub.subscribe();
                    for e in hub.snapshot() {
                        if ws.send(Message::Text(serde_json::to_string(&e).unwrap_or_default())).await.is_err() {
                            return;
                        }
                    }
                    loop {
                        tokio::select! {
                            e = rx.recv() => match e {
                                Ok(e) => { if ws.send(Message::Text(serde_json::to_string(&e).unwrap_or_default())).await.is_err() { return; } }
                                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                                Err(_) => return,
                            },
                            m = ws.next() => match m {
                                None | Some(Err(_)) | Some(Ok(Message::Close(_))) => return,
                                Some(Ok(Message::Text(t))) => {
                                    let cmd = serde_json::from_str::<serde_json::Value>(&t).ok().and_then(|v| v["cmd"].as_str().map(String::from)).unwrap_or_default();
                                    if !cmd.is_empty() {
                                        // some commands read the database or walk folders: keep them off the async worker threads
                                        let h2 = hub.clone();
                                        let c2 = cmd.clone();
                                        let ans = tokio::task::spawn_blocking(move || h2.command(&c2)).await.unwrap_or_else(|_| "command failed".into());
                                        hub.log(format!("ui command {}: {}", crate::net::mask_command(&cmd), crate::net::mask_command(&ans)));
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                });
            }
        });
        Ok(local)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origin_check_matches_the_host_exactly() {
        for ok in ["http://localhost", "http://localhost:5173", "http://127.0.0.1:1420", "tauri://localhost", "http://tauri.localhost", "https://tauri.localhost", "http://[::1]:1420", "null"] {
            assert!(origin_allowed(ok), "{ok}");
        }
        for bad in ["http://localhost.evil.com", "http://127.0.0.1.evil.com", "http://localhostevil.com", "https://evil.com", "http://evil.com/http://localhost", "http://localhost@evil.com", "http://127.0.0.1:abc", "ftp://localhost", ""] {
            assert!(!origin_allowed(bad), "{bad}");
        }
    }

    #[test]
    fn feed_health_and_funnel_keep_only_the_latest_and_never_flood_the_history() {
        let hub = Hub::new();
        for i in 0..2000 {
            hub.emit(EngineEvent::FeedHealth(crate::events::FeedHealthView { ts: i, ..Default::default() }));
            hub.emit(EngineEvent::Funnel(crate::events::FunnelView { ts: i, ..Default::default() }));
        }
        let snap = hub.snapshot();
        assert_eq!(snap.len(), 2, "one health and one funnel event, nothing else");
        assert!(snap.iter().any(|e| matches!(e, EngineEvent::FeedHealth(h) if h.ts == 1999)));
    }
}
