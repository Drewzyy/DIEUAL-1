//! News headline scoring with a fixed keyword table (no guessing, every score can be explained), and freshness decay.
//! A headline alone never triggers a trade: the news lane also needs price and volume to confirm.

use serde::{Deserialize, Serialize};

/// (phrase, weight, class). Phrases are lower case and matched inside the lower cased headline and summary start.
const LEXICON: &[(&str, f64, &str)] = &[
    ("beats estimates", 2.0, "earnings beat"),
    ("beat estimates", 2.0, "earnings beat"),
    ("tops estimates", 2.0, "earnings beat"),
    ("earnings beat", 2.0, "earnings beat"),
    ("raises guidance", 2.5, "guidance raise"),
    ("raises outlook", 2.5, "guidance raise"),
    ("raises forecast", 2.5, "guidance raise"),
    ("boosts guidance", 2.5, "guidance raise"),
    ("fda approval", 3.0, "fda approval"),
    ("fda approves", 3.0, "fda approval"),
    ("positive trial", 2.0, "trial result"),
    ("met primary endpoint", 2.0, "trial result"),
    ("to be acquired", 3.0, "takeover target"),
    ("agrees to be acquired", 3.0, "takeover target"),
    ("buyout offer", 3.0, "takeover target"),
    ("to acquire", 0.5, "acquirer"),
    ("upgrade", 1.5, "analyst upgrade"),
    ("upgraded", 1.5, "analyst upgrade"),
    ("price target raised", 1.0, "analyst upgrade"),
    ("wins contract", 1.5, "contract win"),
    ("awarded contract", 1.5, "contract win"),
    ("share buyback", 1.0, "buyback"),
    ("repurchase program", 1.0, "buyback"),
    ("misses estimates", -2.0, "earnings miss"),
    ("missed estimates", -2.0, "earnings miss"),
    ("earnings miss", -2.0, "earnings miss"),
    ("cuts guidance", -2.5, "guidance cut"),
    ("lowers guidance", -2.5, "guidance cut"),
    ("lowers outlook", -2.5, "guidance cut"),
    ("cuts forecast", -2.5, "guidance cut"),
    ("downgrade", -1.5, "analyst downgrade"),
    ("downgraded", -1.5, "analyst downgrade"),
    ("price target cut", -1.0, "analyst downgrade"),
    ("public offering", -2.5, "offering"),
    ("stock offering", -2.5, "offering"),
    ("share offering", -2.5, "offering"),
    ("dilution", -2.0, "offering"),
    ("going concern", -4.0, "distress"),
    ("bankruptcy", -4.0, "distress"),
    ("chapter 11", -4.0, "distress"),
    ("sec investigation", -3.0, "investigation"),
    ("subpoena", -2.0, "investigation"),
    ("recall", -1.5, "recall"),
    ("lawsuit", -1.0, "lawsuit"),
    ("fda rejects", -3.0, "fda rejection"),
    ("complete response letter", -3.0, "fda rejection"),
];

/// Words that block a small cap entry whatever the score.
const RISK_FLAGS: &[(&str, &str)] = &[("reverse split", "reverse split"), ("trading halt", "trading halt"), ("halted", "trading halt"), ("public offering", "offering or dilution"), ("stock offering", "offering or dilution"), ("going concern", "going concern")];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Scored {
    /// Sum of the matched weights, limited to -6 and 6. Positive is good news.
    pub score: f64,
    pub class: String,
    pub matched: Vec<String>,
    pub risk_flags: Vec<String>,
}

pub fn score_text(headline: &str, summary: &str) -> Scored {
    let mut text = headline.to_lowercase();
    text.push(' ');
    text.push_str(&summary.chars().take(240).collect::<String>().to_lowercase());
    let mut score = 0.0;
    let mut matched: Vec<String> = vec![];
    let mut best: (f64, &str) = (0.0, "");
    for (phrase, w, class) in LEXICON {
        if text.contains(phrase) && !matched.iter().any(|m| m == class) {
            score += w;
            matched.push(class.to_string());
            if w.abs() > best.0.abs() {
                best = (*w, class);
            }
        }
    }
    let mut flags: Vec<String> = vec![];
    for (p, f) in RISK_FLAGS {
        if text.contains(p) && !flags.iter().any(|x| x == f) {
            flags.push(f.to_string());
        }
    }
    Scored { score: score.clamp(-6.0, 6.0), class: best.1.to_string(), matched, risk_flags: flags }
}

/// How much of the score still counts: all of it for 5 minutes, then falling in a straight line to nothing at 30 minutes.
pub fn freshness(age_min: f64) -> f64 {
    if age_min <= 5.0 {
        1.0
    } else if age_min >= 30.0 {
        0.0
    } else {
        (30.0 - age_min) / 25.0
    }
}

pub fn effective_score(s: &Scored, age_min: f64) -> f64 {
    s.score * freshness(age_min)
}

/// What happened to the price after a headline, for the learning log: percent change at +5, +15 and +60 minutes.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct NewsOutcome {
    pub ret5: Option<f64>,
    pub ret15: Option<f64>,
    pub ret60: Option<f64>,
}

pub const OUTCOME_MINUTES: [i64; 3] = [5, 15, 60];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn good_and_bad_headlines() {
        let s = score_text("Acme beats estimates and raises guidance for the year", "");
        assert_eq!(s.score, 4.5);
        assert_eq!(s.class, "guidance raise");
        assert_eq!(s.matched.len(), 2);
        let s = score_text("Widget Corp downgraded by Big Bank", "");
        assert_eq!(s.score, -1.5);
        let s = score_text("Foo announces public offering of 10 million shares", "");
        assert_eq!(s.score, -2.5);
        assert_eq!(s.risk_flags, vec!["offering or dilution"]);
        assert_eq!(score_text("Company holds annual picnic", "").score, 0.0);
    }

    #[test]
    fn a_class_counts_once_and_the_score_is_limited() {
        let s = score_text("Beats estimates, tops estimates, earnings beat", "");
        assert_eq!(s.score, 2.0);
        let s = score_text("FDA approval and raises guidance and to be acquired and upgrade", "");
        assert_eq!(s.score, 6.0);
    }

    #[test]
    fn risk_flags_come_from_the_summary_too() {
        let s = score_text("Tiny Co update", "The board approved a reverse split and a trading halt was lifted");
        assert_eq!(s.risk_flags, vec!["reverse split", "trading halt"]);
    }

    #[test]
    fn freshness_decays_and_old_news_counts_for_nothing() {
        assert_eq!(freshness(0.0), 1.0);
        assert_eq!(freshness(5.0), 1.0);
        assert!((freshness(17.5) - 0.5).abs() < 1e-9);
        assert_eq!(freshness(30.0), 0.0);
        let s = score_text("fda approval", "");
        assert_eq!(effective_score(&s, 40.0), 0.0);
        assert_eq!(effective_score(&s, 2.0), 3.0);
    }
}
