//! Test helpers shared by the pattern memory tests (fake sessions). Compiled only for tests.

use super::calendar::{utc_ms_for, Date};
use super::indicators::Bar;

/// A session of 390 one minute bars. The first 5 minutes stay inside a narrow range around `start`; afterwards the price drifts
/// `drift_pct_per_hour` percent per hour. `vol` is the volume per minute.
pub fn fake_session(date: Date, start: f64, drift_pct_per_hour: f64, vol: f64) -> Vec<Bar> {
    let open = utc_ms_for(date, 570);
    (0..390)
        .map(|i| {
            let base = if i < 5 { start + ((i % 2) as f64 - 0.5) * 0.2 } else { start * (1.0 + drift_pct_per_hour / 100.0 * (i - 5) as f64 / 60.0) };
            let w = ((i * 7) % 11) as f64 / 11.0 - 0.5;
            let c = base + w * 0.02;
            Bar { t: open + i as i64 * 60_000, o: base, h: c.max(base) + 0.02, l: c.min(base) - 0.02, c, v: vol + (i % 5) as f64 * 5.0 }
        })
        .collect()
}
