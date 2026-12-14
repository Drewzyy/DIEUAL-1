//! Low power while the window is hidden. Only the pipe from the engine to the web page is thinned out: the trading engine,
//! the hub history and every notification keep running exactly as before. When the window comes back, the page asks for
//! `get_snapshot` (the hub's latest state) and is exact again at once.
use engine::events::EngineEvent;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// While hidden, the positions list is sent when an open position appears, changes state or closes, and otherwise this often.
const POSITIONS_EVERY: Duration = Duration::from_secs(15);

pub struct UiState {
    /// The desktop window is minimized or hidden (from window events).
    win_hidden: AtomicBool,
    /// The web page says it is hidden (document.visibilityState).
    page_hidden: AtomicBool,
    /// The "Low power when hidden" switch.
    low_power: AtomicBool,
    suppressed: AtomicU64,
    gate: Mutex<PositionsGate>,
}

#[derive(Default)]
struct PositionsGate {
    sig: Option<u64>,
    at: Option<Instant>,
}

impl Default for UiState {
    fn default() -> Self {
        Self { win_hidden: AtomicBool::new(false), page_hidden: AtomicBool::new(false), low_power: AtomicBool::new(true), suppressed: AtomicU64::new(0), gate: Mutex::new(PositionsGate::default()) }
    }
}

impl UiState {
    /// Should the page get live events right now?
    pub fn active(&self) -> bool {
        !self.low_power.load(Ordering::Relaxed) || !(self.win_hidden.load(Ordering::Relaxed) || self.page_hidden.load(Ordering::Relaxed))
    }

    /// Returns true when the value changed.
    pub fn set_win_hidden(&self, hidden: bool) -> bool {
        self.win_hidden.swap(hidden, Ordering::Relaxed) != hidden
    }

    pub fn set_page(&self, visible: bool, low_power: bool) {
        self.page_hidden.store(!visible, Ordering::Relaxed);
        self.low_power.store(low_power, Ordering::Relaxed);
    }

    /// Events held back from the page since the start (for the resource line).
    #[allow(dead_code)]
    pub fn suppressed(&self) -> u64 {
        self.suppressed.load(Ordering::Relaxed)
    }

    /// The one decision: pass this engine event on to the page?
    pub fn allow(&self, e: &EngineEvent) -> bool {
        if self.active() {
            return true;
        }
        let ok = match e {
            // must never be missed
            EngineEvent::Kill(_) | EngineEvent::Extension { .. } => true,
            EngineEvent::Positions { positions, .. } => self.positions_due(positions.iter().map(|p| (p.id, p.state.as_str()))),
            _ => false,
        };
        if !ok {
            self.suppressed.fetch_add(1, Ordering::Relaxed);
        }
        ok
    }

    fn positions_due<'a>(&self, items: impl Iterator<Item = (i64, &'a str)>) -> bool {
        // a cheap signature of "which positions exist and in which state" (prices are left out on purpose)
        let mut sig: u64 = 1469598103934665603;
        for (id, state) in items {
            for b in id.to_le_bytes().iter().chain(state.as_bytes()) {
                sig = (sig ^ *b as u64).wrapping_mul(1099511628211);
            }
        }
        let mut g = self.gate.lock().unwrap();
        let changed = g.sig != Some(sig);
        let stale = g.at.map(|t| t.elapsed() >= POSITIONS_EVERY).unwrap_or(true);
        if changed || stale {
            g.sig = Some(sig);
            g.at = Some(Instant::now());
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine::events::{AgentId, AgentStatus, StatusColor};

    fn status() -> EngineEvent {
        EngineEvent::Status(AgentStatus { agent: AgentId::Executor, color: StatusColor::Green, line: "x".into() })
    }
    fn positions() -> EngineEvent {
        EngineEvent::Positions { ts: 1, positions: vec![] }
    }

    #[test]
    fn everything_passes_while_visible() {
        let u = UiState::default();
        assert!(u.allow(&status()));
    }

    #[test]
    fn hidden_drops_ordinary_events_but_keeps_positions_first_time() {
        let u = UiState::default();
        u.set_page(false, true);
        assert!(!u.allow(&status()));
        assert!(u.allow(&positions()), "first positions snapshot passes");
        assert!(!u.allow(&positions()), "the same positions are held back");
        assert_eq!(u.suppressed(), 2);
    }

    #[test]
    fn switch_off_means_never_hidden() {
        let u = UiState::default();
        u.set_page(false, false);
        assert!(u.allow(&status()));
    }

    #[test]
    fn window_events_count_too() {
        let u = UiState::default();
        assert!(u.set_win_hidden(true));
        assert!(!u.set_win_hidden(true));
        assert!(!u.allow(&status()));
        u.set_win_hidden(false);
        assert!(u.allow(&status()));
    }
}
