//! US market clock in New York time, with no time zone database: the daylight saving rule is computed, the regular holidays
//! are computed (with a fallback of rules), and the broker's calendar answer overrides both when it was fetched.
//! Pure functions, tested without a network.

use std::collections::BTreeMap;

pub type Date = (i32, u32, u32);

pub const OPEN_MIN: u16 = 9 * 60 + 30;
pub const CLOSE_MIN: u16 = 16 * 60;
pub const EARLY_CLOSE_MIN: u16 = 13 * 60;
pub const PRE_OPEN_MIN: u16 = 4 * 60;
pub const AFTER_CLOSE_MIN: u16 = 20 * 60;

/// When after-hours trading ends on a day that closes at `close`: 20:00 on a normal day, four hours after an early close (13:00 to 17:00).
pub fn after_end_min(close: u16) -> u16 {
    if close < CLOSE_MIN { close + 240 } else { AFTER_CLOSE_MIN }
}

pub fn days_from_civil(y: i32, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y as i64 - 1 } else { y as i64 };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m as i64 + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

pub fn civil_from_days(z: i64) -> Date {
    let z = z + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    ((if m <= 2 { y + 1 } else { y }) as i32, m, d)
}

/// 0 = Monday ... 6 = Sunday.
pub fn weekday(days: i64) -> u32 {
    (days + 3).rem_euclid(7) as u32
}

/// The n-th (1 based) given weekday of a month, as days since 1970. `n = 0` means the last one.
fn nth_weekday(y: i32, m: u32, wd: u32, n: u32) -> i64 {
    if n == 0 {
        let next_first = if m == 12 { days_from_civil(y + 1, 1, 1) } else { days_from_civil(y, m + 1, 1) };
        let mut d = next_first - 1;
        while weekday(d) != wd {
            d -= 1;
        }
        return d;
    }
    let first = days_from_civil(y, m, 1);
    let add = (wd + 7 - weekday(first)) % 7;
    first + add as i64 + 7 * (n as i64 - 1)
}

/// Offset of New York from UTC in minutes (-300 winter, -240 summer). DST: second Sunday of March 2:00 local to first Sunday of November 2:00 local.
pub fn et_offset_min(utc_ms: i64) -> i64 {
    let days = utc_ms.div_euclid(86_400_000);
    let (y, _, _) = civil_from_days(days);
    let start = nth_weekday(y, 3, 6, 2) * 86_400_000 + 7 * 3_600_000; // 2:00 EST = 07:00 UTC
    let end = nth_weekday(y, 11, 6, 1) * 86_400_000 + 6 * 3_600_000; // 2:00 EDT = 06:00 UTC
    if utc_ms >= start && utc_ms < end {
        -240
    } else {
        -300
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Et {
    pub date: Date,
    pub minute: u16,
    pub second: u32,
    /// 0 = Monday.
    pub weekday: u32,
    pub days: i64,
}

pub fn to_et(utc_ms: i64) -> Et {
    let local = utc_ms + et_offset_min(utc_ms) * 60_000;
    let days = local.div_euclid(86_400_000);
    let ms_of_day = local.rem_euclid(86_400_000);
    Et { date: civil_from_days(days), minute: (ms_of_day / 60_000) as u16, second: ((ms_of_day / 1000) % 60) as u32, weekday: weekday(days), days }
}

/// UTC ms of a New York wall clock time.
pub fn utc_ms_for(date: Date, minute: u16) -> i64 {
    let local = days_from_civil(date.0, date.1, date.2) * 86_400_000 + minute as i64 * 60_000;
    // the offset depends on the instant: try both and keep the one that maps back
    for off in [-300i64, -240] {
        let utc = local - off * 60_000;
        if et_offset_min(utc) == off {
            return utc;
        }
    }
    local + 300 * 60_000
}

pub fn date_string(d: Date) -> String {
    format!("{:04}-{:02}-{:02}", d.0, d.1, d.2)
}

pub fn parse_date(s: &str) -> Option<Date> {
    let mut it = s.get(..10)?.split('-');
    let y = it.next()?.parse().ok()?;
    let m: u32 = it.next()?.parse().ok()?;
    let d: u32 = it.next()?.parse().ok()?;
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    Some((y, m, d))
}

fn easter(y: i32) -> i64 {
    let a = y % 19;
    let b = y / 100;
    let c = y % 100;
    let d = b / 4;
    let e = b % 4;
    let f = (b + 8) / 25;
    let g = (b - f + 1) / 3;
    let h = (19 * a + b - d - g + 15) % 30;
    let i = c / 4;
    let k = c % 4;
    let l = (32 + 2 * e + 2 * i - h - k) % 7;
    let m = (a + 11 * h + 22 * l) / 451;
    let month = (h + l - 7 * m + 114) / 31;
    let day = (h + l - 7 * m + 114) % 31 + 1;
    days_from_civil(y, month as u32, day as u32)
}

/// A fixed date holiday: a Saturday one is taken on the Friday before, a Sunday one on the Monday after.
fn observed(y: i32, m: u32, d: u32) -> Option<i64> {
    let days = days_from_civil(y, m, d);
    match weekday(days) {
        5 => {
            // a Saturday New Year's Day is not observed on the Friday before (it would fall in the old year)
            if m == 1 && d == 1 {
                None
            } else {
                Some(days - 1)
            }
        }
        6 => Some(days + 1),
        _ => Some(days),
    }
}

/// Regular NYSE holidays of a year, as days since 1970 (rules, used when the broker calendar was not fetched).
pub fn holidays(y: i32) -> Vec<i64> {
    let mut v = vec![];
    v.extend(observed(y, 1, 1));
    v.push(nth_weekday(y, 1, 0, 3)); // Martin Luther King Jr. Day
    v.push(nth_weekday(y, 2, 0, 3)); // Presidents Day
    v.push(easter(y) - 2); // Good Friday
    v.push(nth_weekday(y, 5, 0, 0)); // Memorial Day
    if y >= 2022 {
        v.extend(observed(y, 6, 19));
    }
    v.extend(observed(y, 7, 4));
    v.push(nth_weekday(y, 9, 0, 1)); // Labor Day
    v.push(nth_weekday(y, 11, 3, 4)); // Thanksgiving
    v.extend(observed(y, 12, 25));
    v
}

/// (open, close) in minutes after midnight New York time by rules, or None for a closed day.
pub fn rule_hours(date: Date) -> Option<(u16, u16)> {
    let days = days_from_civil(date.0, date.1, date.2);
    if weekday(days) >= 5 || holidays(date.0).contains(&days) {
        return None;
    }
    let thanksgiving = nth_weekday(date.0, 11, 3, 4);
    let early = days == thanksgiving + 1 || (date.1 == 12 && date.2 == 24) || (date.1 == 7 && date.2 == 3 && weekday(days) <= 3);
    Some((OPEN_MIN, if early { EARLY_CLOSE_MIN } else { CLOSE_MIN }))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Session {
    Closed,
    Pre,
    Regular,
    After,
}

/// The broker calendar: days it listed override the rules, and a day inside the fetched range that it did not list is closed.
#[derive(Debug, Clone, Default)]
pub struct Calendar {
    days: BTreeMap<Date, (u16, u16)>,
    range: Option<(Date, Date)>,
    /// Extended hours trading is on for pre-market and after hours. They widen the data connection window, which also keeps Time Travel waiting.
    ext_pre: bool,
    ext_post: bool,
}

fn hm(s: &str) -> Option<u16> {
    let s = s.trim().replace(':', "");
    if s.len() != 4 {
        return None;
    }
    let h: u16 = s[..2].parse().ok()?;
    let m: u16 = s[2..].parse().ok()?;
    Some(h * 60 + m)
}

impl Calendar {
    /// Parse the answer of the calendar endpoint: `[{"date":"2026-11-27","open":"09:30","close":"13:00"}, ...]`.
    /// `start` and `end` are the dates that were asked for.
    pub fn from_json(text: &str, start: Date, end: Date) -> Result<Calendar, String> {
        let v: serde_json::Value = serde_json::from_str(text).map_err(|_| "the calendar answer was not readable".to_string())?;
        let arr = v.as_array().ok_or("the calendar answer was not a list")?;
        let mut days = BTreeMap::new();
        for e in arr {
            let (Some(d), Some(o), Some(c)) = (e["date"].as_str().and_then(parse_date), e["open"].as_str().and_then(hm), e["close"].as_str().and_then(hm)) else { continue };
            days.insert(d, (o, c));
        }
        if days.is_empty() {
            return Err("the calendar answer had no days".into());
        }
        Ok(Calendar { days, range: Some((start, end)), ext_pre: false, ext_post: false })
    }

    pub fn hours(&self, date: Date) -> Option<(u16, u16)> {
        if let Some((a, b)) = self.range {
            if date >= a && date <= b {
                return self.days.get(&date).copied();
            }
        }
        rule_hours(date)
    }

    pub fn session_at(&self, utc_ms: i64) -> Session {
        let et = to_et(utc_ms);
        match self.hours(et.date) {
            None => Session::Closed,
            Some((o, c)) => {
                if et.minute >= o && et.minute < c {
                    Session::Regular
                } else if et.minute >= PRE_OPEN_MIN && et.minute < o {
                    Session::Pre
                } else if et.minute >= c && et.minute < after_end_min(c) {
                    Session::After
                } else {
                    Session::Closed
                }
            }
        }
    }

    pub fn is_regular(&self, utc_ms: i64) -> bool {
        self.session_at(utc_ms) == Session::Regular
    }

    /// UTC ms of today's close when today is a trading day.
    pub fn close_ms(&self, utc_ms: i64) -> Option<i64> {
        let et = to_et(utc_ms);
        self.hours(et.date).map(|(_, c)| utc_ms_for(et.date, c))
    }

    pub fn open_ms(&self, utc_ms: i64) -> Option<i64> {
        let et = to_et(utc_ms);
        self.hours(et.date).map(|(o, _)| utc_ms_for(et.date, o))
    }

    /// Whole minutes until today's close during the regular session.
    pub fn minutes_to_close(&self, utc_ms: i64) -> Option<i64> {
        if !self.is_regular(utc_ms) {
            return None;
        }
        self.close_ms(utc_ms).map(|c| (c - utc_ms) / 60_000)
    }

    /// The next regular open strictly after `utc_ms` (looks up to 10 days ahead).
    pub fn next_open_ms(&self, utc_ms: i64) -> Option<i64> {
        let et = to_et(utc_ms);
        for add in 0..10 {
            let date = civil_from_days(et.days + add);
            if let Some((o, _)) = self.hours(date) {
                let t = utc_ms_for(date, o);
                if t > utc_ms {
                    return Some(t);
                }
            }
        }
        None
    }

    /// Tell the calendar which extended sessions are being traded. Changes the connection window only.
    pub fn set_extended(&mut self, pre: bool, post: bool) {
        self.ext_pre = pre;
        self.ext_post = post;
    }

    pub fn extended(&self) -> (bool, bool) {
        (self.ext_pre, self.ext_post)
    }

    /// UTC ms of the end of today's after-hours session (20:00, or 17:00 after an early close).
    pub fn after_end_ms(&self, utc_ms: i64) -> Option<i64> {
        let et = to_et(utc_ms);
        self.hours(et.date).map(|(_, c)| utc_ms_for(et.date, after_end_min(c)))
    }

    /// Is it worth keeping the data connection open? Regular hours: from 30 minutes before the open to 10 minutes after the close.
    /// With extended hours on, pre-market starts the window at 4:00 (a few minutes early) and after hours extends it to the end of the
    /// session. Overnight and weekends stay closed, so the laptop rests.
    pub fn wants_connection(&self, utc_ms: i64) -> bool {
        let et = to_et(utc_ms);
        match self.hours(et.date) {
            None => false,
            Some((o, c)) => {
                let start = if self.ext_pre { PRE_OPEN_MIN.saturating_sub(5) } else { o.saturating_sub(30) };
                let end = if self.ext_post { after_end_min(c) } else { c + 10 };
                et.minute >= start && if self.ext_post { et.minute < end } else { et.minute <= end }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(y: i32, m: u32, d: u32, h: u32, min: u32, utc: bool, off: i64) -> i64 {
        let base = days_from_civil(y, m, d) * 86_400_000 + (h as i64 * 60 + min as i64) * 60_000;
        if utc { base } else { base - off * 60_000 }
    }

    #[test]
    fn civil_round_trip_and_weekday() {
        assert_eq!(civil_from_days(days_from_civil(2026, 12, 16)), (2026, 12, 16));
        assert_eq!(weekday(days_from_civil(2026, 12, 16)), 2); // a Wednesday
        assert_eq!(weekday(days_from_civil(1970, 1, 1)), 3); // a Thursday
    }

    #[test]
    fn daylight_saving_switches_on_the_right_sundays() {
        // 2026: starts Sunday March 8, ends Sunday November 1
        assert_eq!(et_offset_min(ms(2026, 3, 8, 6, 59, true, 0)), -300);
        assert_eq!(et_offset_min(ms(2026, 3, 8, 7, 0, true, 0)), -240);
        assert_eq!(et_offset_min(ms(2026, 11, 1, 5, 59, true, 0)), -240);
        assert_eq!(et_offset_min(ms(2026, 11, 1, 6, 0, true, 0)), -300);
        // 2025: March 9 and November 2
        assert_eq!(et_offset_min(ms(2025, 3, 9, 7, 0, true, 0)), -240);
        assert_eq!(et_offset_min(ms(2025, 11, 2, 6, 0, true, 0)), -300);
    }

    #[test]
    fn new_york_time_conversion_both_ways() {
        // 13:30 UTC on 2026-12-16 is 8:30 EST; 13:30 UTC on 2026-07-15 is 9:30 EDT
        let a = to_et(ms(2026, 12, 16, 13, 30, true, 0));
        assert_eq!((a.date, a.minute), ((2026, 12, 16), 8 * 60 + 30));
        let b = to_et(ms(2026, 7, 15, 13, 30, true, 0));
        assert_eq!((b.date, b.minute), ((2026, 7, 15), 9 * 60 + 30));
        assert_eq!(utc_ms_for((2026, 7, 15), OPEN_MIN), ms(2026, 7, 15, 13, 30, true, 0));
        assert_eq!(utc_ms_for((2026, 12, 16), OPEN_MIN), ms(2026, 12, 16, 14, 30, true, 0));
    }

    #[test]
    fn holidays_for_2026() {
        let h: Vec<Date> = holidays(2026).into_iter().map(civil_from_days).collect();
        for d in [(2026, 1, 1), (2026, 1, 19), (2026, 2, 16), (2026, 4, 3), (2026, 5, 25), (2026, 6, 19), (2026, 7, 3), (2026, 9, 7), (2026, 11, 26), (2026, 12, 25)] {
            assert!(h.contains(&d), "{d:?} should be a holiday: {h:?}");
        }
        assert_eq!(h.len(), 10);
        // Saturday New Year's Day 2028 is not moved to Friday Dec 31 2027
        assert!(!holidays(2027).into_iter().map(civil_from_days).any(|d| d == (2027, 12, 31)));
    }

    #[test]
    fn early_closes() {
        assert_eq!(rule_hours((2026, 11, 27)), Some((OPEN_MIN, EARLY_CLOSE_MIN))); // day after Thanksgiving
        assert_eq!(rule_hours((2026, 12, 24)), Some((OPEN_MIN, EARLY_CLOSE_MIN)));
        assert_eq!(rule_hours((2026, 12, 16)), Some((OPEN_MIN, CLOSE_MIN)));
        assert_eq!(rule_hours((2026, 12, 19)), None); // Saturday
        assert_eq!(rule_hours((2026, 12, 25)), None);
    }

    #[test]
    fn sessions() {
        let c = Calendar::default();
        let t = |h, m| ms(2026, 12, 16, h, m, false, -300);
        assert_eq!(c.session_at(t(3, 59)), Session::Closed);
        assert_eq!(c.session_at(t(4, 0)), Session::Pre);
        assert_eq!(c.session_at(t(9, 29)), Session::Pre);
        assert_eq!(c.session_at(t(9, 30)), Session::Regular);
        assert_eq!(c.session_at(t(15, 59)), Session::Regular);
        assert_eq!(c.session_at(t(16, 0)), Session::After);
        assert_eq!(c.session_at(t(20, 0)), Session::Closed);
        assert_eq!(c.minutes_to_close(t(15, 55)), Some(5));
        assert_eq!(c.minutes_to_close(t(16, 5)), None);
    }

    #[test]
    fn broker_calendar_overrides_rules_and_missing_days_in_range_are_closed() {
        // pretend the broker closed Wednesday Dec 16 2026 (a made up closure) and listed Thursday with an early close
        let json = r#"[{"date":"2026-12-15","open":"09:30","close":"16:00"},{"date":"2026-12-17","open":"09:30","close":"13:00"}]"#;
        let c = Calendar::from_json(json, (2026, 12, 14), (2026, 12, 18)).unwrap();
        assert_eq!(c.hours((2026, 12, 16)), None);
        assert_eq!(c.hours((2026, 12, 17)), Some((OPEN_MIN, EARLY_CLOSE_MIN)));
        // outside the range the rules apply
        assert_eq!(c.hours((2026, 12, 22)), Some((OPEN_MIN, CLOSE_MIN)));
        assert!(Calendar::from_json("[]", (2026, 1, 1), (2026, 1, 2)).is_err());
        assert!(Calendar::from_json("nope", (2026, 1, 1), (2026, 1, 2)).is_err());
    }

    #[test]
    fn next_open_skips_the_weekend_and_connection_window() {
        let c = Calendar::default();
        let fri_evening = ms(2026, 12, 18, 22, 0, false, -300);
        assert_eq!(c.next_open_ms(fri_evening), Some(utc_ms_for((2026, 12, 21), OPEN_MIN)));
        assert!(!c.wants_connection(ms(2026, 12, 19, 12, 0, false, -300)));
        assert!(c.wants_connection(ms(2026, 12, 16, 9, 5, false, -300)));
        assert!(!c.wants_connection(ms(2026, 12, 16, 8, 0, false, -300)));
        assert!(c.wants_connection(ms(2026, 12, 16, 16, 5, false, -300)));
        assert!(!c.wants_connection(ms(2026, 12, 16, 16, 30, false, -300)));
    }
}
