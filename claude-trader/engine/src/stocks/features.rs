//! Pattern memory, step one: turn a trading day of one minute bars into "scenarios". A scenario is one 5 minute slot of one day:
//! a short vector of numbers describing the market at that moment, plus what happened afterwards (the forward outcomes).
//! The same function builds the vector for history and for the live market, so the two can be compared.
//! Nothing here looks past the end of the slot it describes, except the forward outcomes, which are stored apart and never fed to a match.

use super::calendar::{self, Date};
use super::econ;
use super::indicators::{self as ind, Bar, Vwap};

pub const NF: usize = 17;
pub const NOUT: usize = 6;
pub const SLOT_MIN: i64 = 5;
pub const SLOTS: usize = 78;
pub const FIRST_SLOT: usize = 1;
pub const LAST_SLOT: usize = 75;

pub const NAMES: [&str; NF] = ["move 5 min", "move 15 min", "move 60 min", "move since open", "distance from VWAP", "opening range position", "relative volume", "gap", "time of day", "day of week", "yesterday's range", "yesterday's move", "breadth", "fear gauge change", "fear gauge level", "event day", "news score"];
/// Fixed quantisation steps (value times this, rounded, stored as i16). They never depend on the data.
const QUANT: [f32; NF] = [1000.0, 1000.0, 1000.0, 1000.0, 1000.0, 1000.0, 1000.0, 1000.0, 10000.0, 1000.0, 1000.0, 1000.0, 10000.0, 1000.0, 1000.0, 1000.0, 1000.0];
pub const OUT_NAMES: [&str; NOUT] = ["+15m", "+30m", "+60m", "to close", "best", "worst"];
const OUT_QUANT: f32 = 100.0;

/// Everything about the day that is known before the first bar: yesterday's numbers, the fear gauge, breadth, the calendar.
#[derive(Debug, Clone, PartialEq)]
pub struct DayContext {
    pub date: Date,
    pub prev_close: Option<f64>,
    pub prev_range_pct: f32,
    pub prev_ret_pct: f32,
    pub atr_daily: Option<f64>,
    pub breadth: f32,
    pub vix_chg: f32,
    pub vix_z: f32,
    pub event: f32,
    /// Usual cumulative volume at the end of each 5 minute slot (same data feed as the bars it is compared with). Empty = unknown.
    pub profile: Vec<f64>,
    pub news: f32,
}

impl DayContext {
    pub fn blank(date: Date) -> DayContext {
        DayContext { date, prev_close: None, prev_range_pct: 0.0, prev_ret_pct: 0.0, atr_daily: None, breadth: 0.5, vix_chg: 0.0, vix_z: 0.0, event: event_value(date), profile: vec![], news: 0.0 }
    }
}

pub fn event_value(date: Date) -> f32 {
    let (fomc, other) = econ::flags(date);
    if fomc { 1.0 } else if other { 0.5 } else { 0.0 }
}

pub fn bar_date(b: &Bar) -> Date {
    calendar::to_et(b.t + 12 * 3_600_000).date
}

fn days_of(d: Date) -> i64 {
    calendar::days_from_civil(d.0, d.1, d.2)
}

/// Daily bars strictly before `date`.
fn before(daily: &[Bar], date: Date) -> &[Bar] {
    let n = daily.partition_point(|b| bar_date(b) < date);
    &daily[..n]
}

/// Build the context for `date` from daily bars. Only bars dated before `date` are read (tested).
pub fn context_for(date: Date, own: &[Bar], sectors: &[&[Bar]], vix: Option<&[Bar]>, profile: Vec<f64>) -> DayContext {
    let mut c = DayContext::blank(date);
    c.profile = profile;
    let d = before(own, date);
    if let Some(last) = d.last() {
        c.prev_close = Some(last.c);
        if last.c > 0.0 {
            c.prev_range_pct = ((last.h - last.l) / last.c * 100.0) as f32;
        }
        if d.len() >= 2 && d[d.len() - 2].c > 0.0 {
            c.prev_ret_pct = ((last.c / d[d.len() - 2].c - 1.0) * 100.0) as f32;
        }
        c.atr_daily = ind::atr(&d[d.len().saturating_sub(40)..], 14);
    }
    let mut up = 0.0;
    let mut n = 0.0;
    for s in sectors {
        let s = before(s, date);
        if s.len() >= 2 {
            n += 1.0;
            if s[s.len() - 1].c > s[s.len() - 2].c {
                up += 1.0;
            }
        }
    }
    if n > 0.0 {
        c.breadth = (up / n) as f32;
    }
    if let Some(v) = vix {
        let v = before(v, date);
        if v.len() >= 2 && v[v.len() - 2].c > 0.0 {
            c.vix_chg = ((v[v.len() - 1].c / v[v.len() - 2].c - 1.0) * 100.0) as f32;
        }
        if v.len() >= 30 {
            // the level as a z score of the log price over the last 120 days (the price series is split adjusted, so it is continuous)
            let w: Vec<f64> = v[v.len().saturating_sub(120)..].iter().filter(|b| b.c > 0.0).map(|b| b.c.ln()).collect();
            if w.len() >= 30 {
                let m = w.iter().sum::<f64>() / w.len() as f64;
                let sd = (w.iter().map(|x| (x - m) * (x - m)).sum::<f64>() / w.len() as f64).sqrt();
                if sd > 1e-9 {
                    c.vix_z = ((w[w.len() - 1] - m) / sd).clamp(-4.0, 4.0) as f32;
                }
            }
        }
    }
    c
}

/// Usual cumulative volume per 5 minute slot from past days of one minute bars (each day one slice, regular session).
pub fn profile_from_days(days: &[&[Bar]]) -> Vec<f64> {
    let mut list: Vec<Vec<f64>> = vec![];
    for d in days {
        let Some(first) = d.first() else { continue };
        let open = first.t - first.t.rem_euclid(SLOT_MIN * 60_000);
        let mut v = vec![0.0; SLOTS];
        for b in d.iter() {
            let s = ((b.t - open) / (SLOT_MIN * 60_000)) as usize;
            if s < SLOTS {
                v[s] += b.v;
            }
        }
        list.push(v);
    }
    ind::cumulative_profile(&list, SLOTS)
}

pub fn quant_of(i: usize) -> f32 {
    QUANT[i]
}

fn q(i: usize, v: f32) -> i16 {
    (v * QUANT[i]).round().clamp(i16::MIN as f32, i16::MAX as f32) as i16
}

pub fn dequant(v: &[i16; NF]) -> [f32; NF] {
    let mut o = [0.0; NF];
    for i in 0..NF {
        o[i] = v[i] as f32 / QUANT[i];
    }
    o
}

/// The feature vector at the end of the slot that holds the last bar of `bars` (bars of one regular session so far, ascending).
/// `rvol_override` lets the live system pass the relative volume it already measures on its own feed.
pub fn slot_features(bars: &[Bar], open_ms: i64, ctx: &DayContext, rvol_override: Option<f64>) -> Option<[f32; NF]> {
    let last = *bars.last()?;
    let first = *bars.first()?;
    let n = bars.len();
    if n < 5 {
        return None;
    }
    let slot = ((last.t - open_ms) / (SLOT_MIN * 60_000)) as usize;
    let c = last.c;
    if c <= 0.0 || first.o <= 0.0 {
        return None;
    }
    let pct = |a: f64, b: f64| if b > 0.0 { ((a / b - 1.0) * 100.0) as f32 } else { 0.0 };
    let back = |k: usize| if n > k { bars[n - 1 - k].c } else { first.o };
    let vw = Vwap::from_bars(bars).value();
    let vd = match (vw, ctx.atr_daily) {
        (Some(v), Some(a)) if a > 0.0 => ((c - v) / a) as f32,
        _ => 0.0,
    };
    let or: Vec<&Bar> = bars.iter().filter(|b| b.t < open_ms + 5 * 60_000).collect();
    let orp = if or.is_empty() {
        0.5
    } else {
        let hi = or.iter().map(|b| b.h).fold(f64::MIN, f64::max);
        let lo = or.iter().map(|b| b.l).fold(f64::MAX, f64::min);
        if hi > lo { (((c - lo) / (hi - lo)) as f32).clamp(-1.0, 2.0) } else { 0.5 }
    };
    let cum: f64 = bars.iter().map(|b| b.v).sum();
    let rvol = rvol_override.or_else(|| ind::relative_volume(cum, &ctx.profile, slot.min(SLOTS - 1))).map(|r| (r as f32).clamp(0.0, 6.0)).unwrap_or(1.0);
    let gap = ctx.prev_close.map(|p| pct(first.o, p)).unwrap_or(0.0);
    let dow = calendar::weekday(days_of(ctx.date)).min(4) as f32 / 4.0;
    Some([
        pct(c, back(5)).clamp(-10.0, 10.0),
        pct(c, back(15)).clamp(-10.0, 10.0),
        pct(c, back(60)).clamp(-15.0, 15.0),
        pct(c, first.o).clamp(-15.0, 15.0),
        vd.clamp(-8.0, 8.0),
        orp,
        rvol,
        gap.clamp(-10.0, 10.0),
        ((slot + 1) as f32 / SLOTS as f32).min(1.0),
        dow,
        ctx.prev_range_pct.clamp(0.0, 15.0),
        ctx.prev_ret_pct.clamp(-15.0, 15.0),
        ctx.breadth,
        ctx.vix_chg.clamp(-25.0, 25.0),
        ctx.vix_z,
        ctx.event,
        ctx.news.clamp(-5.0, 5.0),
    ])
}

/// What happened after the slot: +15, +30, +60 minutes, to the close (percent from the slot's close), and the best and worst
/// excursion until the close. Quantised to hundredths of a percent.
pub fn outcomes(after: &[Bar], c0: f64) -> Option<[i16; NOUT]> {
    if after.is_empty() || c0 <= 0.0 {
        return None;
    }
    let at = |k: usize| after[(k - 1).min(after.len() - 1)].c;
    let p = |x: f64| (((x / c0 - 1.0) * 100.0) as f32 * OUT_QUANT).round().clamp(i16::MIN as f32, i16::MAX as f32) as i16;
    let hi = after.iter().map(|b| b.h).fold(f64::MIN, f64::max);
    let lo = after.iter().map(|b| b.l).fold(f64::MAX, f64::min);
    Some([p(at(15)), p(at(30)), p(at(60)), p(after[after.len() - 1].c), p(hi), p(lo)])
}

pub fn out_pct(v: i16) -> f32 {
    v as f32 / OUT_QUANT
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Row {
    /// Days since 1970 (New York date).
    pub day: i32,
    pub slot: u8,
    pub v: [i16; NF],
    pub f: [i16; NOUT],
}

/// All scenarios of one day. `bars` are the regular session one minute bars, ascending.
pub fn build_day(bars: &[Bar], ctx: &DayContext) -> Vec<Row> {
    let Some(first) = bars.first() else { return vec![] };
    let open = first.t - first.t.rem_euclid(60_000 * SLOT_MIN);
    let day = days_of(ctx.date) as i32;
    let mut out = vec![];
    for s in FIRST_SLOT..=LAST_SLOT {
        let end = open + (s as i64 + 1) * SLOT_MIN * 60_000; // exclusive
        let k = bars.partition_point(|b| b.t < end);
        // the slot must be complete: its last minute bar is present
        if k == 0 || bars[k - 1].t != end - 60_000 {
            continue;
        }
        let Some(f) = slot_features(&bars[..k], open, ctx, None) else { continue };
        let Some(o) = outcomes(&bars[k..], bars[k - 1].c) else { continue };
        let mut v = [0i16; NF];
        for i in 0..NF {
            v[i] = q(i, f[i]);
        }
        out.push(Row { day, slot: s as u8, v, f: o });
    }
    out
}

// ------------------------------------------------------------------ compact storage of one day

pub const ROW_BYTES: usize = 1 + NF * 2 + NOUT * 2;

pub fn encode_rows(rows: &[Row]) -> Vec<u8> {
    let mut b = Vec::with_capacity(rows.len() * ROW_BYTES);
    for r in rows {
        b.push(r.slot);
        for x in r.v.iter().chain(r.f.iter()) {
            b.extend_from_slice(&x.to_le_bytes());
        }
    }
    crate::stocks::store::pack(&b)
}

pub fn decode_rows(day: i32, blob: &[u8]) -> Vec<Row> {
    let Some(raw) = crate::stocks::store::unpack(blob) else { return vec![] };
    raw.chunks_exact(ROW_BYTES)
        .map(|c| {
            let mut v = [0i16; NF];
            let mut f = [0i16; NOUT];
            for i in 0..NF {
                v[i] = i16::from_le_bytes([c[1 + i * 2], c[2 + i * 2]]);
            }
            for i in 0..NOUT {
                let o = 1 + NF * 2 + i * 2;
                f[i] = i16::from_le_bytes([c[o], c[o + 1]]);
            }
            Row { day, slot: c[0], v, f }
        })
        .collect()
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::stocks::calendar::utc_ms_for;

    pub const D: Date = (2026, 12, 16);

    /// A fake session: 390 one minute bars, price drifting `drift` percent per hour with a wiggle, volume 1000 per minute.
    pub fn fake_day(date: Date, start: f64, drift_pct_per_hour: f64) -> Vec<Bar> {
        let open = utc_ms_for(date, 570);
        (0..390)
            .map(|i| {
                let base = start * (1.0 + drift_pct_per_hour / 100.0 * i as f64 / 60.0);
                let w = ((i * 7) % 11) as f64 / 11.0 - 0.5;
                let c = base + w * 0.1;
                Bar { t: open + i as i64 * 60_000, o: base, h: c.max(base) + 0.05, l: c.min(base) - 0.05, c, v: 1000.0 + (i % 5) as f64 * 50.0 }
            })
            .collect()
    }

    #[test]
    fn a_day_gives_slots_with_features_and_outcomes() {
        let bars = fake_day(D, 500.0, 0.2);
        let ctx = DayContext::blank(D);
        let rows = build_day(&bars, &ctx);
        assert_eq!(rows.len(), LAST_SLOT - FIRST_SLOT + 1);
        let r = &rows[10];
        let f = dequant(&r.v);
        assert!(f[3] > 0.0, "price is up since the open in a rising day");
        assert!((f[8] - (r.slot as f32 + 1.0) / 78.0).abs() < 1e-3);
        assert!(out_pct(r.f[3]) > 0.0, "a rising day goes on rising to the close");
        assert!(out_pct(r.f[4]) >= out_pct(r.f[3]) && out_pct(r.f[5]) <= out_pct(r.f[3]));
    }

    #[test]
    fn a_feature_never_depends_on_later_bars() {
        let mut bars = fake_day(D, 500.0, 0.0);
        let ctx = DayContext::blank(D);
        let a = build_day(&bars, &ctx);
        // change everything after minute 200: the vectors of slots that ended before it are identical, only outcomes move
        for b in bars.iter_mut().skip(200) {
            b.c *= 1.05;
            b.h *= 1.05;
            b.l *= 1.05;
            b.o *= 1.05;
        }
        let b = build_day(&bars, &ctx);
        let mut checked = 0;
        for (x, y) in a.iter().zip(b.iter()) {
            if (x.slot as usize + 1) * 5 <= 200 {
                assert_eq!(x.v, y.v, "slot {}", x.slot);
                checked += 1;
            }
        }
        assert!(checked > 30);
        assert_ne!(a[5].f, b[5].f, "the outcomes do see the later bars (that is what they are)");
    }

    #[test]
    fn the_day_context_reads_only_earlier_days() {
        let mk = |d: Date, c: f64| Bar { t: utc_ms_for(d, 0), o: c, h: c + 1.0, l: c - 1.0, c, v: 1.0 };
        let mut own: Vec<Bar> = (1..=28).map(|i| mk((2026, 11, i as u32), 100.0 + i as f64)).collect();
        let sec: Vec<Bar> = (1..=28).map(|i| mk((2026, 11, i as u32), 50.0 + i as f64)).collect();
        let a = context_for((2026, 11, 22), &own, &[&sec], Some(&sec), vec![]);
        // rewrite the future (from the 22nd on): nothing changes
        for b in own.iter_mut().skip(21) {
            b.c = 1.0;
            b.h = 9.0;
            b.l = 0.5;
        }
        let b = context_for((2026, 11, 22), &own, &[&sec], Some(&sec), vec![]);
        assert_eq!(a, b);
        assert_eq!(a.prev_close, Some(121.0));
        assert_eq!(a.breadth, 1.0);
        assert!(a.atr_daily.is_some());
    }

    #[test]
    fn rows_pack_and_unpack_and_stay_small() {
        let rows = build_day(&fake_day(D, 500.0, 0.1), &DayContext::blank(D));
        let blob = encode_rows(&rows);
        assert!(blob.len() < rows.len() * ROW_BYTES, "compressed {} of {}", blob.len(), rows.len() * ROW_BYTES);
        assert_eq!(decode_rows(rows[0].day, &blob), rows);
        assert!(decode_rows(1, b"garbage").is_empty());
    }

    #[test]
    fn relative_volume_uses_the_profile_or_an_override() {
        let bars = fake_day(D, 500.0, 0.0);
        let day2: Vec<Bar> = fake_day((2026, 12, 15), 500.0, 0.0);
        let profile = profile_from_days(&[&day2]);
        assert_eq!(profile.len(), SLOTS);
        let mut ctx = DayContext::blank(D);
        ctx.profile = profile;
        let f = slot_features(&bars[..60], bars[0].t, &ctx, None).unwrap();
        assert!((f[6] - 1.0).abs() < 0.05, "same volume as yesterday gives 1: {}", f[6]);
        assert_eq!(slot_features(&bars[..60], bars[0].t, &ctx, Some(2.5)).unwrap()[6], 2.5);
        assert!(slot_features(&bars[..3], bars[0].t, &ctx, None).is_none());
    }
}
