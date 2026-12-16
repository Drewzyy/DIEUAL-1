//! Finnhub: an optional second news source and a key check. The key goes in a header, never in the address.

use super::alpaca::NewsItem;
use super::http::{scrub, Http};
use serde_json::Value;
use std::sync::Arc;

pub const HOST: &str = "https://finnhub.io";
/// The free plan allows 60 calls a minute: stay under half.
pub const MIN_GAP_MS: u64 = 2_000;

/// `[{"category","datetime":1700000000,"headline","id":1,"related":"AAPL","source","summary","url"}]`
pub fn parse_company_news(text: &str, symbol: &str) -> Result<Vec<NewsItem>, String> {
    let v: Value = serde_json::from_str(text).map_err(|_| "the Finnhub news answer was not readable".to_string())?;
    let a = v.as_array().ok_or("the Finnhub news answer was not a list")?;
    Ok(a.iter()
        .filter_map(|n| {
            let id = n["id"].as_i64()?;
            Some(NewsItem {
                id: format!("finnhub:{id}"),
                source: format!("Finnhub ({})", n["source"].as_str().unwrap_or("news")),
                headline: n["headline"].as_str()?.chars().take(300).collect(),
                summary: n["summary"].as_str().unwrap_or("").chars().take(500).collect(),
                url: n["url"].as_str().unwrap_or("").to_string(),
                symbols: vec![symbol.to_string()],
                ts: n["datetime"].as_i64()? * 1000,
            })
        })
        .collect())
}

pub struct Finnhub {
    http: Arc<dyn Http>,
    key: String,
}

impl Finnhub {
    pub fn new(http: Arc<dyn Http>, key: &str) -> Finnhub {
        Finnhub { http, key: key.into() }
    }

    async fn get(&self, path: &str) -> Result<String, String> {
        match self.http.get(&format!("{HOST}{path}"), &[("X-Finnhub-Token", self.key.clone())]).await {
            Ok((200, b)) => Ok(b),
            Ok((401 | 403, _)) => Err("Finnhub did not accept this key.".into()),
            Ok((429, _)) => Err("Finnhub says too many requests. The app will slow down.".into()),
            Ok((s, _)) => Err(format!("Finnhub answered with an unexpected code ({s}).")),
            Err(e) => Err(scrub(&e, &[&self.key])),
        }
    }

    /// `from` and `to` are dates like 2026-12-16.
    pub async fn company_news(&self, symbol: &str, from: &str, to: &str) -> Result<Vec<NewsItem>, String> {
        parse_company_news(&self.get(&format!("/api/v1/company-news?symbol={symbol}&from={from}&to={to}")).await?, symbol)
    }

    /// The "Test" button: one quote call.
    pub async fn test(&self) -> Result<String, String> {
        let b = self.get("/api/v1/quote?symbol=AAPL").await?;
        let v: Value = serde_json::from_str(&b).map_err(|_| "Finnhub sent an answer the app could not read.".to_string())?;
        if v["c"].as_f64().unwrap_or(0.0) > 0.0 { Ok("OK. Finnhub accepted the key.".into()) } else { Err("Finnhub answered but with no price. Check the key.".into()) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stocks::http::Fake;

    #[test]
    fn parses_company_news() {
        let n = parse_company_news(r#"[{"category":"company","datetime":1797431400,"headline":"Acme wins contract","id":42,"related":"ACME","source":"Reuters","summary":"x","url":"https://e.com/1"},{"headline":"no id"}]"#, "ACME").unwrap();
        assert_eq!(n.len(), 1);
        assert_eq!((n[0].id.as_str(), n[0].ts, n[0].symbols[0].as_str()), ("finnhub:42", 1_797_431_400_000, "ACME"));
        assert!(parse_company_news("{}", "A").is_err());
    }

    #[tokio::test]
    async fn key_is_in_a_header_and_never_in_the_error() {
        let fake = Arc::new(Fake::new(vec![Ok((200, r#"{"c":190.1,"pc":189}"#.into())), Ok((401, "bad".into())), Err("failed with key CKEY1234567890".into())]));
        let f = Finnhub::new(fake.clone(), "CKEY1234567890");
        assert!(f.test().await.unwrap().starts_with("OK"));
        assert!(f.test().await.unwrap_err().contains("did not accept"));
        assert!(!f.test().await.unwrap_err().contains("CKEY"));
        assert!(fake.urls.lock().unwrap().iter().all(|u| !u.contains("CKEY")));
        assert_eq!(fake.headers.lock().unwrap()[0][0].0, "X-Finnhub-Token");
    }
}
