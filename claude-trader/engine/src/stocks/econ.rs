//! A small bundled table of scheduled US economic events (FOMC decisions, CPI, jobs report) for the pattern memory.
//! Sources, read on 2026-12-23 as web search results only (federalreserve.gov and bls.gov could not be opened directly, so no
//! row is marked verified): FOMC 2027 as revised on 2026-11-12 (federalreserve.gov/newsevents/pressreleases/monetary20261112a.htm:
//! October 26-27 is a strategy meeting with no decision, the December meeting became November 16-17), bls.gov/schedule/2027,
//! bls.gov/schedule/2026 and bls.gov/bls/2025-lapse-revised-release-dates.htm (the 2025 shutdown moved or cancelled releases).
//! 2026 CPI and jobs dates partly rest on third party lists. Jobs days 2025-01-10, 02-07, 06-06, 09-05 and FOMC before 2026 and
//! CPI 2023 and 2024 are from memory. CPI 2016 to 2022 and jobs 2016 to 2024 still use a rule that is right only some of the time.
//! A wrong flag adds noise, not a lookahead: the dates are scheduled in advance.

use super::calendar::{civil_from_days, days_from_civil, weekday, Date};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Fomc,
    Cpi,
    Jobs,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Event {
    pub date: Date,
    pub kind: Kind,
    /// Checked against the official source. Always false in this build (no network when it was written).
    pub verified: bool,
    /// Made by a rule instead of read from a list.
    pub approx: bool,
}

pub const FIRST_YEAR: i32 = 2016;
pub const LAST_YEAR: i32 = 2027;

/// FOMC decision days (second day of each scheduled meeting; 2020 includes the two March emergency moves).
const FOMC: &[(i32, &[(u32, u32)])] = &[
    (2016, &[(1, 27), (3, 16), (4, 27), (6, 15), (7, 27), (9, 21), (11, 2), (12, 14)]),
    (2017, &[(2, 1), (3, 15), (5, 3), (6, 14), (7, 26), (9, 20), (11, 1), (12, 13)]),
    (2018, &[(1, 31), (3, 21), (5, 2), (6, 13), (8, 1), (9, 26), (11, 8), (12, 19)]),
    (2019, &[(1, 30), (3, 20), (5, 1), (6, 19), (7, 31), (9, 18), (10, 30), (12, 11)]),
    (2020, &[(1, 29), (3, 3), (3, 16), (4, 29), (6, 10), (7, 29), (9, 16), (11, 5), (12, 16)]),
    (2021, &[(1, 27), (3, 17), (4, 28), (6, 16), (7, 28), (9, 22), (11, 3), (12, 15)]),
    (2022, &[(1, 26), (3, 16), (5, 4), (6, 15), (7, 27), (9, 21), (11, 2), (12, 14)]),
    (2023, &[(2, 1), (3, 22), (5, 3), (6, 14), (7, 26), (9, 20), (11, 1), (12, 13)]),
    (2024, &[(1, 31), (3, 20), (5, 1), (6, 12), (7, 31), (9, 18), (11, 7), (12, 18)]),
    (2025, &[(1, 29), (3, 19), (5, 7), (6, 18), (7, 30), (9, 17), (10, 29), (12, 10)]),
    (2026, &[(1, 28), (3, 18), (4, 29), (6, 17), (7, 29), (9, 16), (10, 28), (12, 9)]),
    (2027, &[(1, 27), (3, 17), (4, 28), (6, 9), (7, 28), (9, 15), (11, 17)]),
];

/// CPI release days by year (the day of release, not the month measured). October 2025 had no release.
const CPI: &[(i32, &[(u32, u32)])] = &[
    (2023, &[(1, 12), (2, 14), (3, 14), (4, 12), (5, 10), (6, 13), (7, 12), (8, 10), (9, 13), (10, 12), (11, 14), (12, 12)]),
    (2024, &[(1, 11), (2, 13), (3, 12), (4, 10), (5, 15), (6, 12), (7, 11), (8, 14), (9, 11), (10, 10), (11, 13), (12, 11)]),
    (2025, &[(1, 15), (2, 12), (3, 12), (4, 10), (5, 13), (6, 11), (7, 15), (8, 12), (9, 11), (10, 24), (12, 18)]),
    (2026, &[(1, 13), (2, 13), (3, 11), (4, 10), (5, 12), (6, 10), (7, 14), (8, 12), (9, 11), (10, 14), (11, 10), (12, 10)]),
    (2027, &[(1, 13), (2, 11), (3, 10), (4, 13), (5, 12), (6, 10), (7, 14), (8, 11), (9, 14), (10, 14), (11, 10), (12, 10)]),
];

/// Jobs report (Employment Situation) release days, listed from 2025 on. Earlier years use the first Friday rule.
const JOBS: &[(i32, &[(u32, u32)])] = &[
    (2025, &[(1, 10), (2, 7), (3, 7), (4, 4), (5, 2), (6, 6), (7, 3), (8, 1), (9, 5), (11, 20), (12, 16)]),
    (2026, &[(1, 9), (2, 11), (3, 6), (4, 3), (5, 8), (6, 5), (7, 2), (8, 7), (9, 4), (10, 2), (11, 6), (12, 4)]),
    (2027, &[(1, 8), (2, 5), (3, 5), (4, 2), (5, 7), (6, 4), (7, 2), (8, 6), (9, 3), (10, 8), (11, 5), (12, 3)]),
];

fn first_friday(y: i32, m: u32) -> Date {
    let d1 = days_from_civil(y, m, 1);
    let add = (4 + 7 - weekday(d1) as i64) % 7; // weekday(): 0 = Monday
    civil_from_days(d1 + add)
}

/// The second Wednesday of the month, used as a rough CPI day when no remembered date exists.
fn second_wednesday(y: i32, m: u32) -> Date {
    let d1 = days_from_civil(y, m, 1);
    let add = (2 + 7 - weekday(d1) as i64) % 7 + 7;
    civil_from_days(d1 + add)
}

/// All events of one year, sorted by date.
pub fn events_in_year(y: i32) -> Vec<Event> {
    let mut v = vec![];
    if let Some((_, l)) = FOMC.iter().find(|(yy, _)| *yy == y) {
        for (m, d) in *l {
            v.push(Event { date: (y, *m, *d), kind: Kind::Fomc, verified: false, approx: false });
        }
    }
    if !(FIRST_YEAR..=LAST_YEAR).contains(&y) {
        return v;
    }
    match JOBS.iter().find(|(yy, _)| *yy == y) {
        Some((_, l)) => v.extend(l.iter().map(|(m, d)| Event { date: (y, *m, *d), kind: Kind::Jobs, verified: false, approx: false })),
        None => v.extend((1..=12u32).map(|m| Event { date: first_friday(y, m), kind: Kind::Jobs, verified: false, approx: true })),
    }
    match CPI.iter().find(|(yy, _)| *yy == y) {
        Some((_, l)) => {
            for (m, d) in *l {
                v.push(Event { date: (y, *m, *d), kind: Kind::Cpi, verified: false, approx: false });
            }
        }
        None => {
            for m in 1..=12u32 {
                v.push(Event { date: second_wednesday(y, m), kind: Kind::Cpi, verified: false, approx: true });
            }
        }
    }
    v.sort_by_key(|e| (e.date, e.kind as u8));
    v
}

/// The flags for one date: (fomc, cpi or jobs).
pub fn flags(date: Date) -> (bool, bool) {
    let ev = events_in_year(date.0);
    (ev.iter().any(|e| e.date == date && e.kind == Kind::Fomc), ev.iter().any(|e| e.date == date && e.kind != Kind::Fomc))
}

pub fn is_fomc(date: Date) -> bool {
    flags(date).0
}

/// Plain sentence for the dashboard.
pub fn caveat() -> &'static str {
    "Event dates are a small built in table. 2025 to 2027 come from web search results of the official schedules, not a direct check. Older CPI and jobs report days are partly a rule and can be wrong."
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fomc_days_and_rule_days() {
        assert!(is_fomc((2022, 9, 21)));
        assert!(is_fomc((2020, 3, 16)));
        assert!(!is_fomc((2022, 9, 22)));
        // first Fridays: 2024-09-06 and 2023-01-06 and 2026-12-04
        assert_eq!(first_friday(2024, 9), (2024, 9, 6));
        assert_eq!(first_friday(2023, 1), (2023, 1, 6));
        assert_eq!(first_friday(2026, 12), (2026, 12, 4));
        assert_eq!(second_wednesday(2025, 1), (2025, 1, 8));
    }

    #[test]
    fn the_2026_and_2027_dates_are_the_published_ones_not_a_rule() {
        for d in [(2027, 11, 17), (2027, 1, 27)] {
            assert!(is_fomc(d), "{d:?}");
        }
        assert!(!is_fomc((2027, 10, 27)) && !is_fomc((2027, 12, 8)), "a strategy meeting and a removed meeting");
        assert_eq!(flags((2026, 2, 11)), (false, true), "the delayed January 2026 jobs report");
        assert_eq!(flags((2026, 2, 6)), (false, false));
        assert_eq!(flags((2027, 1, 8)), (false, true));
        assert_eq!(flags((2027, 1, 1)), (false, false));
        for y in 2025..=2027 {
            assert!(events_in_year(y).iter().all(|e| !e.approx), "{y}");
        }
    }

    #[test]
    fn every_row_is_unverified_and_cpi_2024_is_listed() {
        for y in FIRST_YEAR..=LAST_YEAR {
            let ev = events_in_year(y);
            assert!(!ev.is_empty() && ev.iter().all(|e| !e.verified), "{y}");
            assert!(ev.windows(2).all(|w| w[0].date <= w[1].date));
        }
        assert_eq!(flags((2024, 5, 15)), (false, true));
        assert_eq!(flags((2024, 6, 12)), (true, true), "the 2024 June CPI and FOMC fell on the same day");
        assert!(events_in_year(2015).is_empty());
        assert!(!caveat().contains('\u{2014}'));
    }
}
