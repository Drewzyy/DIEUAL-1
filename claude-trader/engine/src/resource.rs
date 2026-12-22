//! "Resource use" (Settings > Advanced): how much memory the engine holds, how big the database is, and how many events a second it
//! produces. Read-only numbers for the user; nothing here changes how the bot trades.

use serde::Serialize;

/// Memory the process holds in RAM right now (resident set, bytes), or None when this system gives no way to read it.
pub fn rss_bytes() -> Option<u64> {
    #[cfg(target_os = "linux")]
    {
        let s = std::fs::read_to_string("/proc/self/statm").ok()?;
        let pages: u64 = s.split_whitespace().nth(1)?.parse().ok()?;
        // SAFETY: sysconf with a valid constant has no preconditions
        let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
        return Some(pages * if page > 0 { page as u64 } else { 4096 });
    }
    #[cfg(target_os = "macos")]
    {
        let out = std::process::Command::new("ps").args(["-o", "rss=", "-p", &std::process::id().to_string()]).output().ok()?;
        let kb: u64 = String::from_utf8_lossy(&out.stdout).trim().parse().ok()?;
        return Some(kb * 1024);
    }
    #[cfg(windows)]
    {
        #[repr(C)]
        #[allow(non_snake_case)]
        struct ProcessMemoryCounters {
            cb: u32,
            PageFaultCount: u32,
            PeakWorkingSetSize: usize,
            WorkingSetSize: usize,
            QuotaPeakPagedPoolUsage: usize,
            QuotaPagedPoolUsage: usize,
            QuotaPeakNonPagedPoolUsage: usize,
            QuotaNonPagedPoolUsage: usize,
            PagefileUsage: usize,
            PeakPagefileUsage: usize,
        }
        #[link(name = "kernel32")]
        extern "system" {
            fn GetCurrentProcess() -> isize;
            fn K32GetProcessMemoryInfo(process: isize, counters: *mut ProcessMemoryCounters, cb: u32) -> i32;
        }
        let mut c = ProcessMemoryCounters { cb: std::mem::size_of::<ProcessMemoryCounters>() as u32, PageFaultCount: 0, PeakWorkingSetSize: 0, WorkingSetSize: 0, QuotaPeakPagedPoolUsage: 0, QuotaPagedPoolUsage: 0, QuotaPeakNonPagedPoolUsage: 0, QuotaNonPagedPoolUsage: 0, PagefileUsage: 0, PeakPagefileUsage: 0 };
        // SAFETY: the struct matches PROCESS_MEMORY_COUNTERS and `cb` is its size; the pseudo handle of the current process is always valid
        let ok = unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb) };
        return if ok != 0 { Some(c.WorkingSetSize as u64) } else { None };
    }
    #[allow(unreachable_code)]
    None
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResourceUse {
    /// Megabytes of RAM the engine holds (0 when unknown).
    pub ram_mb: f64,
    pub db_mb: f64,
    /// Events produced per second (average since the last reading) and how many of them went on to the screen.
    pub events_per_sec: f64,
    pub sent_per_sec: f64,
    pub coins_tracked: usize,
    pub trades_stored: usize,
    pub life_coins: usize,
    /// Estimated Helius credits used today and the daily budget (0 when the count is not available).
    pub helius_credits: f64,
    pub helius_budget: f64,
    pub line: String,
}

/// "Helius use today: 12,400 credits (est.) of 25,000."
pub fn helius_line(credits: f64, budget: f64) -> String {
    let n = group(credits.round() as i64);
    if budget > 0.0 {
        format!("Helius use today: {n} credits (est.) of {}.", group(budget.round() as i64))
    } else {
        format!("Helius use today: {n} credits (est.).")
    }
}

fn group(n: i64) -> String {
    let s = n.abs().to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    if n < 0 { format!("-{out}") } else { out }
}

/// The plain line shown in Settings: "Engine memory 142 MB, database 36 MB, 24 events a second."
pub fn line(r: &ResourceUse) -> String {
    let ram = if r.ram_mb > 0.0 { format!("{:.0} MB", r.ram_mb) } else { "unknown".to_string() };
    format!("Engine memory {ram}, database {:.0} MB, {:.0} events a second ({:.0} reach the screen). {}", r.db_mb, r.events_per_sec, r.sent_per_sec, helius_line(r.helius_credits, r.helius_budget))
}

#[cfg(test)]
mod helius_line_tests {
    use super::*;

    #[test]
    fn the_resource_line_ends_with_the_helius_estimate() {
        assert_eq!(helius_line(12_400.4, 25_000.0), "Helius use today: 12,400 credits (est.) of 25,000.");
        assert_eq!(helius_line(0.0, 0.0), "Helius use today: 0 credits (est.).");
        let r = ResourceUse { ram_mb: 100.0, db_mb: 20.0, events_per_sec: 5.0, sent_per_sec: 2.0, helius_credits: 1234.0, helius_budget: 25_000.0, ..Default::default() };
        assert!(line(&r).ends_with("Helius use today: 1,234 credits (est.) of 25,000."), "{}", line(&r));
    }
}
