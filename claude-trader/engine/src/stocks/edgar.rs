//! SEC EDGAR 8-K polling: material event filings for the watched tickers. Free, but the SEC allows 10 requests a second at most
//! and requires a User-Agent that says who is asking, so the app asks for the user's email and never invents one.

use super::http::Http;
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::Arc;

pub const TICKERS_URL: &str = "https://www.sec.gov/files/company_tickers.json";

/// The spacing between two requests: far below the 10 a second limit.
pub const MIN_GAP_MS: u64 = 250;

pub fn user_agent(email: &str) -> String {
    format!("ClaudeTrader paper research {email}")
}

/// `{"0":{"cik_str":320193,"ticker":"AAPL","title":"Apple Inc."}, ...}` into ticker to a 10 digit CIK.
pub fn parse_tickers(text: &str) -> Result<BTreeMap<String, String>, String> {
    let v: Value = serde_json::from_str(text).map_err(|_| "the ticker list was not readable".to_string())?;
    let m = v.as_object().ok_or("the ticker list was not a list")?;
    let mut out = BTreeMap::new();
    for e in m.values() {
        if let (Some(c), Some(t)) = (e["cik_str"].as_u64(), e["ticker"].as_str()) {
            out.insert(t.to_ascii_uppercase(), format!("{c:010}"));
        }
    }
    if out.is_empty() {
        return Err("the ticker list was empty".into());
    }
    Ok(out)
}

pub fn submissions_url(cik: &str) -> String {
    format!("https://data.sec.gov/submissions/CIK{cik}.json")
}

#[derive(Debug, Clone, PartialEq)]
pub struct Filing {
    pub accession: String,
    pub date: String,
    pub items: Vec<String>,
    pub url: String,
}

/// Recent 8-K filings from a submissions answer: `{"filings":{"recent":{"form":[],"accessionNumber":[],"filingDate":[],"items":[],"primaryDocument":[]}}}`.
pub fn parse_8k(text: &str, cik: &str) -> Result<Vec<Filing>, String> {
    let v: Value = serde_json::from_str(text).map_err(|_| "the filing list was not readable".to_string())?;
    let r = &v["filings"]["recent"];
    let forms = r["form"].as_array().ok_or("the filing list had no forms")?;
    let get = |k: &str, i: usize| r[k].as_array().and_then(|a| a.get(i)).and_then(|x| x.as_str()).unwrap_or("").to_string();
    let mut out = vec![];
    for (i, f) in forms.iter().enumerate() {
        if f.as_str() != Some("8-K") {
            continue;
        }
        let acc = get("accessionNumber", i);
        let doc = get("primaryDocument", i);
        if acc.is_empty() {
            continue;
        }
        let url = format!("https://www.sec.gov/Archives/edgar/data/{}/{}/{}", cik.trim_start_matches('0'), acc.replace('-', ""), doc);
        out.push(Filing { accession: acc, date: get("filingDate", i), items: get("items", i).split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect(), url });
        if out.len() >= 10 {
            break;
        }
    }
    Ok(out)
}

/// A score and flags from the 8-K item codes. Positive and negative follow the plain meaning of the item.
pub fn item_score(items: &[String]) -> (f64, Vec<String>, String) {
    let mut score = 0.0;
    let mut flags = vec![];
    let mut label = String::new();
    for i in items {
        let (w, flag, text) = match i.as_str() {
            "1.03" => (-4.0, Some("bankruptcy"), "bankruptcy or receivership"),
            "3.01" => (-3.0, Some("delisting notice"), "delisting notice"),
            "3.02" => (-2.0, Some("offering or dilution"), "unregistered sale of shares"),
            "4.02" => (-3.0, Some("restated financials"), "financials should not be relied on"),
            "5.02" => (-0.5, None, "officer or director change"),
            "2.05" => (-1.0, None, "exit or restructuring costs"),
            "2.02" => (0.0, None, "results of operations (earnings)"),
            "1.01" => (0.5, None, "new material agreement"),
            "8.01" => (0.0, None, "other event"),
            _ => (0.0, None, ""),
        };
        score += w;
        if let Some(f) = flag {
            flags.push(f.to_string());
        }
        if label.is_empty() && !text.is_empty() {
            label = text.to_string();
        }
    }
    (score, flags, label)
}

pub struct Edgar {
    http: Arc<dyn Http>,
    ua: String,
}

impl Edgar {
    pub fn new(http: Arc<dyn Http>, email: &str) -> Edgar {
        Edgar { http, ua: user_agent(email) }
    }

    async fn get(&self, url: &str) -> Result<String, String> {
        match self.http.get(url, &[("User-Agent", self.ua.clone())]).await {
            Ok((200, b)) => Ok(b),
            Ok((403, _)) => Err("The SEC refused the request. Check the email in Settings, the SEC asks to be told who is calling.".into()),
            Ok((429, _)) => Err("The SEC says too many requests. The app will slow down.".into()),
            Ok((s, _)) => Err(format!("The SEC answered with an unexpected code ({s}).")),
            Err(e) => Err(crate::net::mask(&e)),
        }
    }

    pub async fn tickers(&self) -> Result<BTreeMap<String, String>, String> {
        parse_tickers(&self.get(TICKERS_URL).await?)
    }

    pub async fn recent_8k(&self, cik: &str) -> Result<Vec<Filing>, String> {
        parse_8k(&self.get(&submissions_url(cik)).await?, cik)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stocks::http::Fake;

    const TICKERS: &str = r#"{"0":{"cik_str":320193,"ticker":"AAPL","title":"Apple Inc."},"1":{"cik_str":789019,"ticker":"msft","title":"Microsoft"}}"#;
    const SUBS: &str = r#"{"filings":{"recent":{"form":["10-Q","8-K","8-K"],"accessionNumber":["0000320193-26-000001","0000320193-26-000002","0000320193-26-000003"],"filingDate":["2026-12-01","2026-12-10","2026-12-15"],"items":["","2.02,9.01","3.02"],"primaryDocument":["q.htm","a8k.htm","b8k.htm"]}}}"#;

    #[test]
    fn tickers_map_to_ten_digit_ciks() {
        let m = parse_tickers(TICKERS).unwrap();
        assert_eq!(m["AAPL"], "0000320193");
        assert_eq!(m["MSFT"], "0000789019");
        assert!(parse_tickers("{}").is_err());
        assert_eq!(submissions_url("0000320193"), "https://data.sec.gov/submissions/CIK0000320193.json");
    }

    #[test]
    fn only_8k_forms_with_links_and_items() {
        let f = parse_8k(SUBS, "0000320193").unwrap();
        assert_eq!(f.len(), 2);
        assert_eq!(f[0].items, vec!["2.02", "9.01"]);
        assert_eq!(f[0].url, "https://www.sec.gov/Archives/edgar/data/320193/000032019326000002/a8k.htm");
        assert_eq!(f[1].date, "2026-12-15");
        assert!(parse_8k("{}", "1").is_err());
    }

    #[test]
    fn item_codes_become_scores_and_flags() {
        let (s, f, l) = item_score(&["3.02".to_string()]);
        assert_eq!((s, f, l.as_str()), (-2.0, vec!["offering or dilution".to_string()], "unregistered sale of shares"));
        let (s, f, _) = item_score(&["2.02".to_string(), "9.01".to_string()]);
        assert_eq!((s, f.len()), (0.0, 0));
        assert_eq!(item_score(&["1.03".to_string(), "3.01".to_string()]).0, -7.0);
    }

    #[tokio::test]
    async fn requests_carry_the_users_email_and_errors_are_plain() {
        let fake = Arc::new(Fake::new(vec![Ok((200, TICKERS.into())), Ok((403, "".into()))]));
        let e = Edgar::new(fake.clone(), "me@example.com");
        assert_eq!(e.tickers().await.unwrap().len(), 2);
        assert!(e.recent_8k("0000320193").await.unwrap_err().contains("email"));
        let h = fake.headers.lock().unwrap()[0].clone();
        assert_eq!(h[0], ("User-Agent".to_string(), "ClaudeTrader paper research me@example.com".to_string()));
    }
}
