//! A small bundled table of scheduled US economic events (FOMC decisions, CPI, jobs report) for the pattern memory.
//! It was compiled from memory while the official sites were unreachable, so EVERY row is marked unverified. Only the FOMC rows
//! come from a published schedule as remembered; the jobs report rows follow the usual "first Friday" rule and the CPI rows are
//! exact only for 2023 and 2024 (remembered), the other years use a rule that is right only some of the time. A wrong flag adds
//! noise, not a lookahead: the dates are scheduled in advance. The walk forward check decides whether the flags help at all.
//! Sources to check against: federalreserve.gov/monetarypolicy/fomccalendars.htm, bls.gov/schedule/news_release/cpi.htm and empsit.htm.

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
    (2027, &[(1, 27), (3, 17), (4, 28), (6, 9), (7, 28), (9, 15), (10, 27), (12, 8)]),
];

/// CPI release days remembered for 2023 and 2024.
const CPI: &[(i32, &[(u32, u32)])] = &[
    (2023, &[(1, 12), (2, 14), (3, 14), (4, 12), (5, 10), (6, 13), (7, 12), (8, 10), (9, 13), (10, 12), (11, 14), (12, 12)]),
    (2024, &[(1, 11), (2, 13), (3, 12), (4, 10), (5, 15), (6, 12), (7, 11), (8, 14), (9, 11), (10, 10), (11, 13), (12, 11)]),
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
    for m in 1..=12u32 {
        v.push(Event { date: first_friday(y, m), kind: Kind::Jobs, verified: false, approx: true });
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
    "Event dates are a small table written from memory (FOMC from the published schedule, CPI exact only for 2023 and 2024, jobs report by the first Friday rule). None is verified yet."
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
