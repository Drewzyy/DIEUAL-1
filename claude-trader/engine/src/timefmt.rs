//! Time helpers. "Local day" uses the OS local UTC offset (DST aware, read per instant) unless `CT_TZ_OFFSET_MINUTES`
//! is set, which wins. Under `cfg(test)` the default is UTC so tests do not depend on the machine.

#[cfg(not(test))]
fn env_override() -> Option<i64> {
    static V: std::sync::OnceLock<Option<i64>> = std::sync::OnceLock::new();
    *V.get_or_init(|| std::env::var("CT_TZ_OFFSET_MINUTES").ok().and_then(|s| s.trim().parse().ok()))
}

/// Local UTC offset in minutes at the instant `ms`.
pub fn offset_minutes_at(ms: i64) -> i64 {
    #[cfg(test)]
    {
        let _ = ms;
        std::env::var("CT_TZ_OFFSET_MINUTES").ok().and_then(|s| s.trim().parse().ok()).unwrap_or(0)
    }
    #[cfg(not(test))]
    {
        if let Some(v) = env_override() {
            return v;
        }
        use chrono::{Local, Offset, TimeZone};
        match Local.timestamp_millis_opt(ms) {
            chrono::LocalResult::Single(t) => t.offset().fix().local_minus_utc() as i64 / 60,
            chrono::LocalResult::Ambiguous(t, _) => t.offset().fix().local_minus_utc() as i64 / 60,
            chrono::LocalResult::None => 0,
        }
    }
}

/// Local UTC offset in minutes right now.
pub fn offset_minutes() -> i64 {
    offset_minutes_at(now_utc_ms())
}

pub fn offset_ms() -> i64 {
    offset_minutes() * 60_000
}

/// Offset in ms at the instant `ms` (use this when bucketing a past timestamp into a local day).
pub fn offset_ms_at(ms: i64) -> i64 {
    offset_minutes_at(ms) * 60_000
}

/// Start (UTC ms) of the local day containing `ms`.
pub fn local_day_start(ms: i64) -> i64 {
    day_start_with(ms, offset_ms_at(ms))
}

pub fn day_start_with(ms: i64, off: i64) -> i64 {
    (ms + off) - (ms + off).rem_euclid(86_400_000) - off
}

fn now_utc_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

fn civil(days: i64) -> (i64, i64, i64) {
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// `2026-11-25T15:02:11-08:00` style timestamp in the local offset.
pub fn iso_local(ms: i64) -> String {
    let off = offset_minutes_at(ms);
    let local = ms + off * 60_000;
    let secs = local.div_euclid(1000);
    let (days, rem) = (secs.div_euclid(86400), secs.rem_euclid(86400));
    let (y, m, d) = civil(days);
    let sign = if off < 0 { '-' } else { '+' };
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}{sign}{:02}:{:02}", rem / 3600, rem % 3600 / 60, rem % 60, off.abs() / 60, off.abs() % 60)
}

/// `2026-11-25` for the local day of `ms`.
pub fn date_local(ms: i64) -> String {
    let local = ms + offset_ms_at(ms);
    let (y, m, d) = civil(local.div_euclid(86_400_000));
    format!("{y:04}-{m:02}-{d:02}")
}

/// `2026-11-25` for the UTC day of `ms` (recording files use UTC so a replay never depends on the PC's time zone).
pub fn date_utc(ms: i64) -> String {
    let (y, m, d) = civil(ms.div_euclid(86_400_000));
    format!("{y:04}-{m:02}-{d:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_known_instants() {
        std::env::remove_var("CT_TZ_OFFSET_MINUTES");
        assert_eq!(iso_local(0), "1970-01-01T00:00:00+00:00");
        assert_eq!(iso_local(1_764_082_931_000), "2025-11-25T15:02:11+00:00");
        assert_eq!(date_local(1_764_082_931_000), "2025-11-25");
    }

    #[test]
    fn local_day_start_is_midnight_in_the_offset() {
        let t = 1_764_082_931_000i64; // 2025-11-25T15:02:11Z = 07:02 at -08:00
        let utc_midnight = t - t.rem_euclid(86_400_000);
        let off = -8 * 3_600_000;
        assert_eq!(day_start_with(t, off), utc_midnight + 8 * 3_600_000);
        assert_eq!(day_start_with(utc_midnight + 3_600_000, off), utc_midnight - 16 * 3_600_000);
        assert_eq!(day_start_with(t, 0), utc_midnight);
    }
}
