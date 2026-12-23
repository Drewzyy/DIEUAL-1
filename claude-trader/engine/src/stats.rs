//! Small statistics used to judge strategies: a deterministic bootstrap range for the mean return per trade.
//!
//! Why: a learning change used to be applied when 10 trades beat the main lane on P/L. With a few trades per side a gap shows up
//! by luck all the time (a 10 against 10 split can show a big "difference" from nothing). The rule now is: the holdout trades
//! (trades the change never saw) must have a mean return above 0 AND the lower end of the 95% bootstrap range of that mean must be
//! above 0.

use crate::curve::Rng;

pub fn mean(xs: &[f64]) -> f64 {
    if xs.is_empty() { 0.0 } else { xs.iter().sum::<f64>() / xs.len() as f64 }
}

/// 95% percentile bootstrap range of the mean: resample with replacement `resamples` times, take the 2.5% and 97.5% points of
/// the resampled means. Deterministic for a given `seed`. Returns (mean, low, high); None for fewer than 2 values.
pub fn bootstrap_mean_ci(xs: &[f64], resamples: u32, seed: u64) -> Option<(f64, f64, f64)> {
    if xs.len() < 2 || resamples < 100 {
        return None;
    }
    let n = xs.len();
    let mut rng = Rng::new(seed);
    let mut means: Vec<f64> = (0..resamples)
        .map(|_| {
            let mut s = 0.0;
            for _ in 0..n {
                s += xs[(rng.f64() * n as f64) as usize % n];
            }
            s / n as f64
        })
        .collect();
    means.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let at = |q: f64| means[(((means.len() - 1) as f64) * q).round() as usize];
    Some((mean(xs), at(0.025), at(0.975)))
}

/// Like `bootstrap_mean_ci`, but draws runs of `block` neighbouring values (a moving block bootstrap), for a series in time order
/// whose neighbours are alike. Returns (mean, low, high); None with fewer than two blocks of data.
pub fn block_bootstrap_mean_ci(xs: &[f64], block: usize, resamples: u32, seed: u64) -> Option<(f64, f64, f64)> {
    let (n, block) = (xs.len(), block.max(1));
    if n < 2 * block || resamples < 100 {
        return None;
    }
    let mut rng = Rng::new(seed);
    let starts = n - block + 1;
    let mut means: Vec<f64> = (0..resamples)
        .map(|_| {
            let (mut s, mut k) = (0.0, 0);
            while k < n {
                let a = (rng.f64() * starts as f64) as usize % starts;
                for x in &xs[a..a + block.min(n - k)] {
                    s += x;
                    k += 1;
                }
            }
            s / n as f64
        })
        .collect();
    means.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let at = |q: f64| means[(((means.len() - 1) as f64) * q).round() as usize];
    Some((mean(xs), at(0.025), at(0.975)))
}

/// Fewest separate clusters (coins) a range or a test needs before it says anything.
pub const MIN_CLUSTERS: usize = 10;

/// Values grouped by their key (the coin): trades on one coin move together, so they count as one piece of evidence.
fn by_cluster<'a>(xs: &[(&'a str, f64)]) -> Vec<(f64, u32)> {
    let mut g: std::collections::BTreeMap<&str, (f64, u32)> = Default::default();
    for (k, v) in xs {
        let e = g.entry(k).or_default();
        e.0 += v;
        e.1 += 1;
    }
    g.into_values().collect()
}

/// 95% bootstrap range of the mean that draws whole clusters, not single values. Returns (mean, low, high).
pub fn cluster_bootstrap_mean_ci(xs: &[(&str, f64)], resamples: u32, seed: u64) -> Option<(f64, f64, f64)> {
    let cl = by_cluster(xs);
    let g = cl.len();
    if g < 2 || resamples < 100 {
        return None;
    }
    let mut rng = Rng::new(seed);
    let mut means: Vec<f64> = (0..resamples)
        .map(|_| {
            let (mut s, mut n) = (0.0, 0u32);
            for _ in 0..g {
                let c = cl[(rng.f64() * g as f64) as usize % g];
                s += c.0;
                n += c.1;
            }
            s / n.max(1) as f64
        })
        .collect();
    means.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let at = |q: f64| means[(((means.len() - 1) as f64) * q).round() as usize];
    Some((cl.iter().map(|c| c.0).sum::<f64>() / xs.len() as f64, at(0.025), at(0.975)))
}

/// One sided p value for "the mean is above 0", a t test with cluster robust errors (clusters are coins, degrees of freedom
/// clusters - 1). None with fewer than `MIN_CLUSTERS` clusters or when the values do not vary at all (no claim either way).
/// Used where many things are compared at once: a bootstrap cannot resolve the very small p values that needs.
pub fn cluster_t_p(xs: &[(&str, f64)]) -> Option<f64> {
    let cl = by_cluster(xs);
    let g = cl.len();
    if g < MIN_CLUSTERS {
        return None;
    }
    let n = xs.len() as f64;
    let m = cl.iter().map(|c| c.0).sum::<f64>() / n;
    let ss: f64 = cl.iter().map(|c| (c.0 - c.1 as f64 * m).powi(2)).sum();
    let se = (g as f64 / (g - 1) as f64 * ss).sqrt() / n;
    if !(se > 1e-12) {
        return None;
    }
    let (t, df) = (m / se, (g - 1) as f64);
    let tail = 0.5 * inc_beta(df / 2.0, 0.5, df / (df + t * t));
    Some(if t > 0.0 { tail } else { 1.0 - tail })
}

/// The same test for separate trades (each its own cluster).
pub fn t_p(xs: &[f64]) -> Option<f64> {
    let keys: Vec<String> = (0..xs.len()).map(|i| i.to_string()).collect();
    let v: Vec<(&str, f64)> = keys.iter().zip(xs).map(|(k, x)| (k.as_str(), *x)).collect();
    cluster_t_p(&v)
}

/// Benjamini-Hochberg: which of these p values stand out when all of them were looked at, keeping the expected share of false
/// finds at `q`.
pub fn benjamini_hochberg(ps: &[f64], q: f64) -> Vec<bool> {
    let mut sorted: Vec<f64> = ps.to_vec();
    sorted.sort_by(f64::total_cmp);
    let m = sorted.len() as f64;
    let cut = sorted.iter().enumerate().rev().find(|(i, p)| **p <= q * (*i as f64 + 1.0) / m).map(|(_, p)| *p);
    ps.iter().map(|p| cut.is_some_and(|c| *p <= c)).collect()
}

fn ln_gamma(x: f64) -> f64 {
    const C: [f64; 6] = [76.18009172947146, -86.50532032941677, 24.01409824083091, -1.231739572450155, 0.1208650973866179e-2, -0.5395239384953e-5];
    let t = x + 5.5;
    let t = t - (x + 0.5) * t.ln();
    let ser = C.iter().enumerate().fold(1.000000000190015, |s, (i, c)| s + c / (x + 1.0 + i as f64));
    -t + (2.5066282746310005 * ser / x).ln()
}

/// Regularized incomplete beta function (continued fraction).
fn inc_beta(a: f64, b: f64, x: f64) -> f64 {
    if x <= 0.0 {
        return 0.0;
    }
    if x >= 1.0 {
        return 1.0;
    }
    if x > (a + 1.0) / (a + b + 2.0) {
        return 1.0 - inc_beta(b, a, 1.0 - x);
    }
    let front = (ln_gamma(a + b) - ln_gamma(a) - ln_gamma(b) + a * x.ln() + b * (1.0 - x).ln()).exp() / a;
    let tiny = |v: f64| if v.abs() < 1e-30 { 1e-30 } else { v };
    let (mut c, mut d) = (1.0, 1.0 / tiny(1.0 - (a + b) * x / (a + 1.0)));
    let mut h = d;
    for i in 1..200 {
        let m = i as f64;
        for num in [m * (b - m) * x / ((a + 2.0 * m - 1.0) * (a + 2.0 * m)), -(a + m) * (a + b + m) * x / ((a + 2.0 * m) * (a + 2.0 * m + 1.0))] {
            d = 1.0 / tiny(1.0 + num * d);
            c = tiny(1.0 + num / c);
            h *= d * c;
        }
        if (d * c - 1.0).abs() < 1e-12 {
            break;
        }
    }
    front * h
}

/// Is this list of per-trade returns good enough to promote: at least `min_n` trades, mean above 0, lower 95% bound above 0.
/// Returns the verdict and a plain sentence with the numbers (returns are fractions: 0.02 = +2%).
pub fn holdout_verdict(returns: &[f64], min_n: u32, resamples: u32) -> (bool, String) {
    let n = returns.len() as u32;
    if n < min_n {
        return (false, format!("Not enough holdout trades: {n} (needs {min_n})."));
    }
    let seed = 0x5EED_u64 ^ (n as u64).wrapping_mul(0x9E37_79B9) ^ (returns.iter().sum::<f64>() * 1e9) as i64 as u64;
    match bootstrap_mean_ci(returns, resamples, seed) {
        None => (false, format!("Not enough holdout trades to measure: {n}.")),
        Some((m, lo, hi)) => {
            let ok = m > 0.0 && lo > 0.0;
            let range = format!("{n} trades, mean {:+.2}% per trade, 95% range {:+.2}% to {:+.2}%", m * 100.0, lo * 100.0, hi * 100.0);
            (ok, if ok { format!("{range}: the lower end is above 0.") } else if m <= 0.0 { format!("{range}: the mean is not above 0.") } else { format!("{range}: the lower end is not above 0, so this could be luck.") })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bootstrap_is_deterministic_and_brackets_the_mean() {
        let xs: Vec<f64> = (0..40).map(|i| if i % 4 == 0 { -0.01 } else { 0.02 }).collect();
        let a = bootstrap_mean_ci(&xs, 2000, 7).unwrap();
        let b = bootstrap_mean_ci(&xs, 2000, 7).unwrap();
        assert_eq!(a, b);
        assert!(a.1 < a.0 && a.0 < a.2, "{a:?}");
        assert!((a.0 - 0.0125).abs() < 1e-12);
        assert!(bootstrap_mean_ci(&xs[..1], 2000, 7).is_none());
        // a constant sample has a zero-width range
        let c = bootstrap_mean_ci(&[0.01; 30], 500, 1).unwrap();
        assert!((c.1 - 0.01).abs() < 1e-12 && (c.2 - 0.01).abs() < 1e-12);
    }

    #[test]
    fn blocks_give_a_wider_range_when_good_and_bad_days_come_in_runs() {
        let xs: Vec<f64> = (0..200).map(|i| if (i / 10) % 2 == 0 { 0.02 } else { -0.01 }).collect();
        let a = bootstrap_mean_ci(&xs, 2000, 7).unwrap();
        let b = block_bootstrap_mean_ci(&xs, 10, 2000, 7).unwrap();
        assert!(b.2 - b.1 > 1.5 * (a.2 - a.1), "{a:?} {b:?}");
        assert!(block_bootstrap_mean_ci(&xs[..9], 5, 2000, 7).is_none());
    }

    #[test]
    fn a_clearly_positive_holdout_passes_and_a_lucky_looking_one_does_not() {
        let good: Vec<f64> = (0..30).map(|i| if i % 5 == 0 { -0.01 } else { 0.03 }).collect();
        let (ok, why) = holdout_verdict(&good, 20, 4000);
        assert!(ok, "{why}");
        // positive mean but noisy: 12 wins of +10%, 12 losses of -9%: mean +0.5%, range crosses 0
        let noisy: Vec<f64> = (0..24).map(|i| if i % 2 == 0 { 0.10 } else { -0.09 }).collect();
        assert!(mean(&noisy) > 0.0);
        let (ok, why) = holdout_verdict(&noisy, 20, 4000);
        assert!(!ok && why.contains("lower end is not above 0"), "{why}");
        let (ok, why) = holdout_verdict(&[-0.02; 30], 20, 4000);
        assert!(!ok && why.contains("mean is not above 0"), "{why}");
        let (ok, why) = holdout_verdict(&good[..10], 20, 4000);
        assert!(!ok && why.contains("Not enough holdout trades"), "{why}");
    }

    #[test]
    fn t_p_values_match_the_tables_and_clusters_count_once() {
        // Student t: P(T > 2.228) with 10 degrees of freedom is 0.025
        assert!((0.5 * inc_beta(5.0, 0.5, 10.0 / (10.0 + 2.228f64 * 2.228)) - 0.025).abs() < 2e-4);
        let xs: Vec<f64> = (0..30).map(|i| 0.02 + (i % 3) as f64 * 0.01).collect();
        assert!(t_p(&xs).unwrap() < 1e-6);
        assert!(t_p(&xs.iter().map(|x| -x).collect::<Vec<_>>()).unwrap() > 0.999);
        assert_eq!(t_p(&[0.01; 30]), None, "no variation, no claim");
        assert_eq!(t_p(&xs[..5]), None, "too few");
        // the same 30 values on only three coins is three pieces of evidence, not thirty
        let few: Vec<(&str, f64)> = xs.iter().enumerate().map(|(i, x)| (["a", "b", "c"][i % 3], *x)).collect();
        assert_eq!(cluster_t_p(&few), None);
        let ten: Vec<String> = (0..10).map(|i| format!("m{i}")).collect();
        let noisy: Vec<(&str, f64)> = (0..100).map(|i| (ten[i % 10].as_str(), if i % 10 < 6 { 0.05 } else { -0.05 })).collect();
        let single: Vec<f64> = noisy.iter().map(|x| x.1).collect();
        assert!(cluster_t_p(&noisy).unwrap() > 5.0 * t_p(&single).unwrap(), "clustered trades are weaker evidence");
        let a = cluster_bootstrap_mean_ci(&noisy, 2000, 1).unwrap();
        let b = bootstrap_mean_ci(&single, 2000, 1).unwrap();
        assert!(a.2 - a.1 > 1.5 * (b.2 - b.1), "{a:?} {b:?}");
    }

    #[test]
    fn benjamini_hochberg_needs_more_when_more_is_tried() {
        assert_eq!(benjamini_hochberg(&[0.02], 0.05), vec![true]);
        let mut many = vec![0.5; 40];
        many[0] = 0.02;
        assert!(!benjamini_hochberg(&many, 0.05)[0], "one lucky looking result among forty");
        many[0] = 0.0005;
        assert_eq!(benjamini_hochberg(&many, 0.05).iter().filter(|x| **x).count(), 1);
        // the classic step up: all three pass although the smallest alone is above 0.05/3
        assert_eq!(benjamini_hochberg(&[0.02, 0.03, 0.04], 0.05), vec![true; 3]);
        assert!(benjamini_hochberg(&[], 0.05).is_empty());
    }

    #[test]
    fn the_ten_against_ten_luck_case_is_not_promoted() {
        // 10 trades, 6 wins: the old "beats main" idea would call this a win. The range says it is noise.
        let r = [0.04, -0.03, 0.05, -0.04, 0.03, -0.02, 0.06, 0.02, -0.05, -0.01];
        assert!(mean(&r) > 0.0);
        assert!(!holdout_verdict(&r, 10, 4000).0);
    }
}
