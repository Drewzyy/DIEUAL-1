//! Technical indicators, pure functions on plain numbers. Every function is checked against a hand worked series in the tests.
//! Where there is not enough data the answer is None (never a made up number).

#[derive(Debug, Clone, Copy, PartialEq, Default, serde::Serialize, serde::Deserialize)]
pub struct Bar {
    /// Start of the bar, UTC milliseconds.
    pub t: i64,
    pub o: f64,
    pub h: f64,
    pub l: f64,
    pub c: f64,
    pub v: f64,
}

pub fn sma_last(xs: &[f64], n: usize) -> Option<f64> {
    if n == 0 || xs.len() < n {
        return None;
    }
    Some(xs[xs.len() - n..].iter().sum::<f64>() / n as f64)
}

/// Exponential average of every point: the first `n - 1` entries are NaN, the first real one is the simple average of the first `n`.
pub fn ema_series(xs: &[f64], n: usize) -> Vec<f64> {
    let mut out = vec![f64::NAN; xs.len()];
    if n == 0 || xs.len() < n {
        return out;
    }
    let a = 2.0 / (n as f64 + 1.0);
    let mut e = xs[..n].iter().sum::<f64>() / n as f64;
    out[n - 1] = e;
    for i in n..xs.len() {
        e = xs[i] * a + e * (1.0 - a);
        out[i] = e;
    }
    out
}

pub fn ema_last(xs: &[f64], n: usize) -> Option<f64> {
    ema_series(xs, n).last().copied().filter(|v| v.is_finite())
}

/// Wilder RSI of the last close.
pub fn rsi(closes: &[f64], n: usize) -> Option<f64> {
    if n == 0 || closes.len() < n + 1 {
        return None;
    }
    let (mut g, mut l) = (0.0, 0.0);
    for i in 1..=n {
        let d = closes[i] - closes[i - 1];
        if d >= 0.0 { g += d } else { l -= d }
    }
    let (mut ag, mut al) = (g / n as f64, l / n as f64);
    for i in n + 1..closes.len() {
        let d = closes[i] - closes[i - 1];
        let (gg, ll) = if d >= 0.0 { (d, 0.0) } else { (0.0, -d) };
        ag = (ag * (n as f64 - 1.0) + gg) / n as f64;
        al = (al * (n as f64 - 1.0) + ll) / n as f64;
    }
    if al == 0.0 {
        return Some(if ag == 0.0 { 50.0 } else { 100.0 });
    }
    Some(100.0 - 100.0 / (1.0 + ag / al))
}

/// MACD line, signal line and histogram of the last point (12, 26, 9 by default).
pub fn macd(closes: &[f64], fast: usize, slow: usize, signal: usize) -> Option<(f64, f64, f64)> {
    if closes.len() < slow + signal {
        return None;
    }
    let f = ema_series(closes, fast);
    let s = ema_series(closes, slow);
    let line: Vec<f64> = f.iter().zip(&s).filter(|(a, b)| a.is_finite() && b.is_finite()).map(|(a, b)| a - b).collect();
    let sig = ema_last(&line, signal)?;
    let m = *line.last()?;
    Some((m, sig, m - sig))
}

fn true_range(prev_close: Option<f64>, b: &Bar) -> f64 {
    match prev_close {
        Some(pc) => (b.h - b.l).max((b.h - pc).abs()).max((b.l - pc).abs()),
        None => b.h - b.l,
    }
}

/// Wilder average true range of the last bar.
pub fn atr(bars: &[Bar], n: usize) -> Option<f64> {
    if n == 0 || bars.len() < n + 1 {
        return None;
    }
    let tr: Vec<f64> = (1..bars.len()).map(|i| true_range(Some(bars[i - 1].c), &bars[i])).collect();
    let mut a = tr[..n].iter().sum::<f64>() / n as f64;
    for t in &tr[n..] {
        a = (a * (n as f64 - 1.0) + t) / n as f64;
    }
    Some(a)
}

/// (middle, upper, lower) with the population standard deviation of the last `n` closes.
pub fn bollinger(closes: &[f64], n: usize, k: f64) -> Option<(f64, f64, f64)> {
    let m = sma_last(closes, n)?;
    let w = &closes[closes.len() - n..];
    let var = w.iter().map(|x| (x - m) * (x - m)).sum::<f64>() / n as f64;
    let sd = var.sqrt();
    Some((m, m + k * sd, m - k * sd))
}

/// Session VWAP with volume weighted standard deviation bands. Feed it each bar of the day once, in order.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct Vwap {
    pv: f64,
    pv2: f64,
    v: f64,
}

impl Vwap {
    pub fn add(&mut self, b: &Bar) {
        if b.v <= 0.0 {
            return;
        }
        let p = (b.h + b.l + b.c) / 3.0;
        self.pv += p * b.v;
        self.pv2 += p * p * b.v;
        self.v += b.v;
    }
    pub fn from_bars(bars: &[Bar]) -> Vwap {
        let mut w = Vwap::default();
        for b in bars {
            w.add(b);
        }
        w
    }
    pub fn value(&self) -> Option<f64> {
        if self.v > 0.0 { Some(self.pv / self.v) } else { None }
    }
    pub fn sd(&self) -> Option<f64> {
        let m = self.value()?;
        Some((self.pv2 / self.v - m * m).max(0.0).sqrt())
    }
    /// (vwap, upper, lower) at `k` standard deviations.
    pub fn bands(&self, k: f64) -> Option<(f64, f64, f64)> {
        let m = self.value()?;
        let s = self.sd()?;
        Some((m, m + k * s, m - k * s))
    }
}

/// Combine 1 minute bars into `minutes` minute bars aligned to the clock (UTC based, which is aligned in New York too for 5, 15 and 30).
pub fn aggregate(bars: &[Bar], minutes: i64) -> Vec<Bar> {
    let w = minutes * 60_000;
    let mut out: Vec<Bar> = vec![];
    for b in bars {
        let slot = b.t.div_euclid(w) * w;
        match out.last_mut() {
            Some(last) if last.t == slot => {
                last.h = last.h.max(b.h);
                last.l = last.l.min(b.l);
                last.c = b.c;
                last.v += b.v;
            }
            _ => out.push(Bar { t: slot, ..*b }),
        }
    }
    out
}

/// Opening range of the first `minutes` minutes after `open_ms`: (high, low, complete). Complete once `now_ms` is past the range.
pub fn opening_range(bars: &[Bar], open_ms: i64, minutes: i64, now_ms: i64) -> Option<(f64, f64, bool)> {
    let end = open_ms + minutes * 60_000;
    let mut hi = f64::MIN;
    let mut lo = f64::MAX;
    let mut any = false;
    for b in bars.iter().filter(|b| b.t >= open_ms && b.t < end) {
        hi = hi.max(b.h);
        lo = lo.min(b.l);
        any = true;
    }
    if any { Some((hi, lo, now_ms >= end)) } else { None }
}

/// Average cumulative volume by time slot over past days. `days[d][s]` is the volume traded in slot `s` of day `d`.
/// Returns the average of the running totals, so `profile[s]` is "what is usually traded by the end of slot s".
pub fn cumulative_profile(days: &[Vec<f64>], slots: usize) -> Vec<f64> {
    let mut sum = vec![0.0; slots];
    let mut n = 0.0;
    for d in days {
        if d.is_empty() {
            continue;
        }
        let mut run = 0.0;
        for s in 0..slots {
            run += d.get(s).copied().unwrap_or(0.0);
            sum[s] += run;
        }
        n += 1.0;
    }
    if n == 0.0 {
        return vec![];
    }
    sum.iter().map(|x| x / n).collect()
}

/// Time of day relative volume: volume so far today divided by the usual volume by the same time.
pub fn relative_volume(today_cum: f64, profile: &[f64], slot: usize) -> Option<f64> {
    let usual = *profile.get(slot)?;
    if usual <= 0.0 { None } else { Some(today_cum / usual) }
}

/// The days levels a lane reads. All optional: a missing level means the rule that needs it does not fire.
#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Levels {
    pub prev_high: Option<f64>,
    pub prev_low: Option<f64>,
    pub prev_close: Option<f64>,
    pub pre_high: Option<f64>,
    pub pre_low: Option<f64>,
}

/// Gap from the previous close to a price, in percent.
pub fn gap_pct(prev_close: f64, price: f64) -> Option<f64> {
    if prev_close > 0.0 { Some((price / prev_close - 1.0) * 100.0) } else { None }
}

/// Highest high and lowest low of bars in a window (premarket levels from the 4:00 to 9:30 bars).
pub fn range_of(bars: &[Bar], from_ms: i64, to_ms: i64) -> Option<(f64, f64)> {
    let w: Vec<&Bar> = bars.iter().filter(|b| b.t >= from_ms && b.t < to_ms).collect();
    if w.is_empty() {
        return None;
    }
    Some((w.iter().map(|b| b.h).fold(f64::MIN, f64::max), w.iter().map(|b| b.l).fold(f64::MAX, f64::min)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn b(t: i64, h: f64, l: f64, c: f64, v: f64) -> Bar {
        Bar { t, o: c, h, l, c, v }
    }
    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn ema_hand_series() {
        let xs: Vec<f64> = (1..=10).map(|x| x as f64).collect();
        let e = ema_series(&xs, 3);
        assert!(e[0].is_nan() && e[1].is_nan());
        assert!(close(e[2], 2.0));
        assert!(close(e[3], 3.0)); // 4*0.5 + 2*0.5
        assert!(close(e[9], 9.0)); // a straight line trails by (n-1)/2 = 1
        assert_eq!(ema_last(&xs[..2], 3), None);
        assert!(close(sma_last(&xs, 4).unwrap(), 8.5));
    }

    #[test]
    fn rsi_hand_series() {
        // n = 2, closes 10 11 10 11: first averages 0.5 / 0.5, then a +1 move gives gain 0.75 loss 0.25, RS 3, RSI 75
        assert!(close(rsi(&[10.0, 11.0, 10.0, 11.0], 2).unwrap(), 75.0));
        assert!(close(rsi(&[1.0, 2.0, 3.0, 4.0], 2).unwrap(), 100.0));
        assert!(close(rsi(&[4.0, 3.0, 2.0, 1.0], 2).unwrap(), 0.0));
        assert!(close(rsi(&[5.0, 5.0, 5.0], 2).unwrap(), 50.0));
        assert_eq!(rsi(&[1.0, 2.0], 2), None);
    }

    #[test]
    fn macd_flat_and_rising() {
        let flat = vec![10.0; 60];
        let (m, s, h) = macd(&flat, 12, 26, 9).unwrap();
        assert!(close(m, 0.0) && close(s, 0.0) && close(h, 0.0));
        let up: Vec<f64> = (0..80).map(|x| 100.0 + x as f64).collect();
        let (m, s, _) = macd(&up, 12, 26, 9).unwrap();
        assert!(m > 0.0 && s > 0.0 && m > s - 1e-9);
        assert_eq!(macd(&flat[..20], 12, 26, 9), None);
    }

    #[test]
    fn atr_hand_series() {
        let bars = [b(0, 10.0, 8.0, 9.0, 1.0), b(1, 11.0, 9.0, 10.0, 1.0), b(2, 12.0, 10.0, 11.0, 1.0), b(3, 15.0, 11.0, 14.0, 1.0)];
        assert!(close(atr(&bars[..3], 2).unwrap(), 2.0));
        // the next true range is 4: (2 * 1 + 4) / 2 = 3
        assert!(close(atr(&bars, 2).unwrap(), 3.0));
        assert_eq!(atr(&bars[..2], 2), None);
        // a gap counts: previous close 9, next bar 20 to 19
        let g = [b(0, 10.0, 8.0, 9.0, 1.0), b(1, 20.0, 19.0, 20.0, 1.0)];
        assert!(close(atr(&g, 1).unwrap(), 11.0));
    }

    #[test]
    fn bollinger_hand_series() {
        let (m, u, l) = bollinger(&[1.0, 2.0, 3.0, 4.0, 5.0], 5, 2.0).unwrap();
        assert!(close(m, 3.0));
        assert!((u - (3.0 + 2.0 * 2.0f64.sqrt())).abs() < 1e-9 && (l - (3.0 - 2.0 * 2.0f64.sqrt())).abs() < 1e-9);
        assert_eq!(bollinger(&[1.0], 5, 2.0), None);
    }

    #[test]
    fn vwap_and_bands() {
        let mut w = Vwap::default();
        assert_eq!(w.value(), None);
        w.add(&b(0, 10.0, 10.0, 10.0, 100.0));
        w.add(&b(1, 12.0, 12.0, 12.0, 100.0));
        assert!(close(w.value().unwrap(), 11.0));
        assert!(close(w.sd().unwrap(), 1.0));
        let (m, u, l) = w.bands(2.0).unwrap();
        assert!(close(m, 11.0) && close(u, 13.0) && close(l, 9.0));
        // a bar with no volume changes nothing
        w.add(&b(2, 50.0, 50.0, 50.0, 0.0));
        assert!(close(w.value().unwrap(), 11.0));
    }

    #[test]
    fn aggregate_five_minute_bars() {
        let mut v = vec![];
        for i in 0..10 {
            v.push(b(i * 60_000, 10.0 + i as f64, 9.0, 9.5 + i as f64, 10.0));
        }
        let a = aggregate(&v, 5);
        assert_eq!(a.len(), 2);
        assert!(close(a[0].h, 14.0) && close(a[0].l, 9.0) && close(a[0].c, 13.5) && close(a[0].v, 50.0) && close(a[0].o, 9.5));
        assert!(close(a[1].h, 19.0) && close(a[1].c, 18.5));
    }

    #[test]
    fn opening_range_and_levels() {
        let open = 1_000_000 * 60_000;
        let bars: Vec<Bar> = (0..8).map(|i| b(open + i * 60_000, 10.0 + i as f64, 9.0 - i as f64 * 0.1, 10.0, 5.0)).collect();
        let (h, l, done) = opening_range(&bars, open, 5, open + 4 * 60_000).unwrap();
        assert!(close(h, 14.0) && close(l, 8.6) && !done);
        let (_, _, done) = opening_range(&bars, open, 5, open + 5 * 60_000).unwrap();
        assert!(done);
        assert_eq!(opening_range(&bars, open + 100 * 60_000, 5, open), None);
        let (ph, pl) = range_of(&bars, open + 2 * 60_000, open + 4 * 60_000).unwrap();
        assert!(close(ph, 13.0) && close(pl, 8.7));
        assert!(close(gap_pct(100.0, 103.0).unwrap(), 3.0));
        assert_eq!(gap_pct(0.0, 1.0), None);
    }

    #[test]
    fn relative_volume_by_time_of_day() {
        // two past days, 3 slots: day A 10,10,10 and day B 20,0,10 -> running totals avg 15, 20, 30
        let p = cumulative_profile(&[vec![10.0, 10.0, 10.0], vec![20.0, 0.0, 10.0]], 3);
        assert_eq!(p, vec![15.0, 20.0, 30.0]);
        assert!(close(relative_volume(40.0, &p, 1).unwrap(), 2.0));
        assert_eq!(relative_volume(50.0, &p, 7), None);
        assert!(cumulative_profile(&[], 3).is_empty());
    }
}
