//! A tiny HTTP seam so every network client can be tested from recorded answers. The real one uses the app's shared client.
//! Nothing here logs a header or a key.

use async_trait::async_trait;
use std::collections::VecDeque;
use std::sync::Mutex;

#[async_trait]
pub trait Http: Send + Sync {
    /// GET with extra headers. Returns (status, body). The error text never contains a key.
    async fn get(&self, url: &str, headers: &[(&str, String)]) -> Result<(u16, String), String>;
}

pub struct Real;

#[async_trait]
impl Http for Real {
    async fn get(&self, url: &str, headers: &[(&str, String)]) -> Result<(u16, String), String> {
        let mut r = crate::net::http_client().get(url).timeout(std::time::Duration::from_secs(12));
        for (k, v) in headers {
            r = r.header(*k, v);
        }
        match r.send().await {
            Ok(resp) => {
                let st = resp.status().as_u16();
                let body = resp.text().await.map_err(|_| "the answer could not be read".to_string())?;
                Ok((st, body))
            }
            Err(e) if e.is_timeout() => Err("no answer within 12 seconds".into()),
            Err(_) => Err("could not connect, check the internet connection".into()),
        }
    }
}

/// Remove the secrets from any text before it is stored or shown.
pub fn scrub(text: &str, secrets: &[&str]) -> String {
    let mut out = crate::net::mask(text);
    for s in secrets {
        if s.len() >= 6 {
            out = out.replace(s, "***");
        }
    }
    out
}

/// Spacing for a rate limit given as calls per minute. Pure: the caller passes the clock.
pub struct Pacer {
    per_min: usize,
    calls: Mutex<VecDeque<i64>>,
}

impl Pacer {
    pub fn new(per_min: usize) -> Pacer {
        Pacer { per_min: per_min.max(1), calls: Mutex::new(VecDeque::new()) }
    }
    /// Record a call at `now` and return how many milliseconds to wait first so no 60 second window holds more than the limit.
    pub fn reserve(&self, now: i64) -> i64 {
        let mut c = self.calls.lock().unwrap();
        while c.front().map(|t| now - *t >= 60_000).unwrap_or(false) {
            c.pop_front();
        }
        let wait = if c.len() >= self.per_min { (c[c.len() - self.per_min] + 60_000 - now).max(0) } else { 0 };
        c.push_back(now + wait);
        wait
    }
}

/// Test double: answers in order and remembers the urls it was asked.
pub struct Fake {
    pub answers: Mutex<VecDeque<Result<(u16, String), String>>>,
    pub urls: Mutex<Vec<String>>,
    pub headers: Mutex<Vec<Vec<(String, String)>>>,
}

impl Fake {
    pub fn new(a: Vec<Result<(u16, String), String>>) -> Fake {
        Fake { answers: Mutex::new(a.into()), urls: Default::default(), headers: Default::default() }
    }
}

#[async_trait]
impl Http for Fake {
    async fn get(&self, url: &str, headers: &[(&str, String)]) -> Result<(u16, String), String> {
        self.urls.lock().unwrap().push(url.to_string());
        self.headers.lock().unwrap().push(headers.iter().map(|(k, v)| (k.to_string(), v.clone())).collect());
        self.answers.lock().unwrap().pop_front().unwrap_or_else(|| Err("no more answers".into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrub_hides_secrets_and_query_keys() {
        let t = scrub("failed https://x/?api-key=abc&y=1 with PKABCDEF1234567890 and s3cr3tVALUE", &["PKABCDEF1234567890", "s3cr3tVALUE", "ab"]);
        assert!(!t.contains("PKABCDEF") && !t.contains("s3cr3t") && !t.contains("=abc"));
        assert!(t.contains("with ***"));
    }

    #[test]
    fn pacer_keeps_a_window_under_the_limit() {
        let p = Pacer::new(3);
        assert_eq!(p.reserve(0), 0);
        assert_eq!(p.reserve(10), 0);
        assert_eq!(p.reserve(20), 0);
        // the fourth call must wait until the first leaves the window (at 60,000)
        assert_eq!(p.reserve(30), 59_970);
        // later calls are pushed behind it
        assert!(p.reserve(40) >= 59_960);
        // after a long quiet time there is no wait
        assert_eq!(p.reserve(1_000_000), 0);
    }
}
