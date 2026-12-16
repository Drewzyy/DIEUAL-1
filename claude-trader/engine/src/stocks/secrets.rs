//! Keys for the stock venue, kept in the operating system's secure storage exactly like the Helius key.
//! Never in config.json, the database, logs or the page. The page only receives masked hints.
//! The SEC contact email is not a secret: it goes in the database settings.

use crate::net::mask;
use crate::secrets::{KeyStore, MemoryBackend};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

pub const ALPACA_KEY_ID: &str = "alpaca-key-id";
pub const ALPACA_SECRET: &str = "alpaca-secret";
pub const FINNHUB_KEY: &str = "finnhub-key";

pub struct StockSecrets {
    make: Box<dyn Fn(&str) -> KeyStore + Send + Sync>,
    cache: Mutex<BTreeMap<String, (std::time::Instant, Option<String>)>>,
}

const CACHE_SECS: u64 = 60;

impl StockSecrets {
    pub fn system(dir: std::path::PathBuf) -> StockSecrets {
        StockSecrets {
            cache: Default::default(),
            make: Box::new(move |name| {
                let acct: &'static str = match name {
                    ALPACA_KEY_ID => "stock-alpaca-key-id",
                    ALPACA_SECRET => "stock-alpaca-secret",
                    _ => "stock-finnhub-key",
                };
                KeyStore::system_named(dir.clone(), acct, &format!("stock-{name}.enc"))
            }),
        }
    }

    pub fn in_memory() -> StockSecrets {
        let map: Arc<Mutex<BTreeMap<String, Arc<MemoryBackend>>>> = Default::default();
        StockSecrets {
            cache: Default::default(),
            make: Box::new(move |name| {
                let b = map.lock().unwrap().entry(name.to_string()).or_insert_with(|| Arc::new(MemoryBackend::new())).clone();
                KeyStore::with_backends(Some(b), Arc::new(MemoryBackend::new()))
            }),
        }
    }

    /// Forget what was read from secure storage, so the next read sees what another part of the app just saved or removed.
    pub fn clear_cache(&self) {
        self.cache.lock().unwrap().clear();
    }

    pub fn get(&self, name: &str) -> Option<String> {
        if let Some((at, v)) = self.cache.lock().unwrap().get(name) {
            if at.elapsed().as_secs() < CACHE_SECS {
                return v.clone();
            }
        }
        let v = (self.make)(name).load().filter(|v| !v.is_empty());
        self.cache.lock().unwrap().insert(name.to_string(), (std::time::Instant::now(), v.clone()));
        v
    }

    fn set(&self, name: &str, value: &str) -> Result<(), String> {
        self.cache.lock().unwrap().remove(name);
        (self.make)(name).save_raw(value).map(|_| ()).map_err(|e| mask(&e))
    }

    fn remove(&self, name: &str) {
        self.cache.lock().unwrap().remove(name);
        let _ = (self.make)(name).remove();
    }

    /// Both Alpaca values are checked before either is saved.
    pub fn save_alpaca(&self, key_id: &str, secret: &str) -> Result<(), String> {
        let k = validate_key_id(key_id)?;
        let s = validate_secret(secret)?;
        self.set(ALPACA_KEY_ID, &k)?;
        self.set(ALPACA_SECRET, &s)
    }

    pub fn remove_alpaca(&self) {
        self.remove(ALPACA_KEY_ID);
        self.remove(ALPACA_SECRET);
    }

    pub fn save_finnhub(&self, key: &str) -> Result<(), String> {
        let k = validate_finnhub(key)?;
        self.set(FINNHUB_KEY, &k)
    }

    pub fn remove_finnhub(&self) {
        self.remove(FINNHUB_KEY);
    }

    pub fn alpaca(&self) -> Option<(String, String)> {
        Some((self.get(ALPACA_KEY_ID)?, self.get(ALPACA_SECRET)?))
    }

    pub fn status(&self) -> KeyStatus {
        let id = self.get(ALPACA_KEY_ID);
        let sec = self.get(ALPACA_SECRET);
        let fin = self.get(FINNHUB_KEY);
        KeyStatus {
            alpaca_saved: id.is_some() && sec.is_some(),
            alpaca_hint: match (&id, &sec) {
                (Some(i), Some(_)) => hint(i),
                (Some(_), None) | (None, Some(_)) => "Only one of the two values is saved. Paste both again.".into(),
                _ => "No keys saved".into(),
            },
            finnhub_saved: fin.is_some(),
            finnhub_hint: fin.as_deref().map(hint).unwrap_or_else(|| "No key saved".into()),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct KeyStatus {
    pub alpaca_saved: bool,
    pub alpaca_hint: String,
    pub finnhub_saved: bool,
    pub finnhub_hint: String,
}

fn hint(k: &str) -> String {
    let c: Vec<char> = k.chars().collect();
    if c.len() < 8 {
        return "saved".into();
    }
    format!("saved, ends in ...{}", c[c.len() - 4..].iter().collect::<String>())
}

pub fn validate_key_id(k: &str) -> Result<String, String> {
    let k = k.trim().to_string();
    if k.is_empty() {
        return Err("Paste the Key ID first.".into());
    }
    if k.len() < 12 || k.len() > 64 || k.chars().any(|c| !c.is_ascii_alphanumeric()) {
        return Err("That does not look like an Alpaca Key ID. It is a short code of letters and numbers.".into());
    }
    if k.to_ascii_uppercase().starts_with("AK") {
        return Err("That looks like a key for a real money account. This version of the app is paper only. Use the keys from the Paper Trading side of your Alpaca account (they start with PK).".into());
    }
    Ok(k)
}

pub fn validate_secret(s: &str) -> Result<String, String> {
    let s = s.trim().to_string();
    if s.is_empty() {
        return Err("Paste the Secret first.".into());
    }
    if s.len() < 20 || s.len() > 100 || s.chars().any(|c| !(c.is_ascii_alphanumeric() || matches!(c, '/' | '+' | '=' | '_' | '-'))) {
        return Err("That does not look like an Alpaca Secret. Copy it again from the Alpaca page, with no spaces.".into());
    }
    Ok(s)
}

pub fn validate_finnhub(k: &str) -> Result<String, String> {
    let k = k.trim().to_string();
    if k.is_empty() {
        return Err("Paste the Finnhub key first.".into());
    }
    if k.len() < 12 || k.len() > 64 || k.chars().any(|c| !c.is_ascii_alphanumeric()) {
        return Err("That does not look like a Finnhub key. It is a code of letters and numbers.".into());
    }
    Ok(k)
}

/// The SEC asks for a contact in the User-Agent. A plain check, not a full address parser.
pub fn validate_email(e: &str) -> Result<String, String> {
    let e = e.trim().to_string();
    let ok = e.len() <= 120 && e.matches('@').count() == 1 && !e.contains(' ') && e.split('@').nth(1).map(|d| d.contains('.') && !d.starts_with('.') && !d.ends_with('.')).unwrap_or(false) && !e.starts_with('@');
    if ok { Ok(e) } else { Err("Type your email address, like name@example.com.".into()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "PKABCDEFGHIJKLMN1234";
    const SEC: &str = "abcdEFGH1234ijklMNOP5678qrstUVWX9012yz";

    #[test]
    fn saves_both_and_shows_only_a_hint() {
        let s = StockSecrets::in_memory();
        assert!(!s.status().alpaca_saved);
        s.save_alpaca(ID, SEC).unwrap();
        let st = s.status();
        assert!(st.alpaca_saved);
        assert_eq!(st.alpaca_hint, "saved, ends in ...1234");
        assert!(!serde_json::to_string(&st).unwrap().contains(SEC));
        assert_eq!(s.alpaca(), Some((ID.to_string(), SEC.to_string())));
        s.remove_alpaca();
        assert!(!s.status().alpaca_saved);
        assert_eq!(s.alpaca(), None);
    }

    #[test]
    fn bad_values_are_refused_before_anything_is_saved() {
        let s = StockSecrets::in_memory();
        assert!(s.save_alpaca("short", SEC).is_err());
        assert!(s.save_alpaca(ID, "bad secret with spaces and more more").is_err());
        assert!(s.alpaca().is_none());
        // a live key (starts with AK) is refused in this paper only version
        let e = s.save_alpaca("AKABCDEFGHIJKLMN1234", SEC).unwrap_err();
        assert!(e.contains("paper only"));
        assert!(s.get(ALPACA_KEY_ID).is_none());
        assert!(validate_finnhub("c1234abcd5678efgh9012").is_ok());
        assert!(validate_finnhub("x y").is_err());
    }

    #[test]
    fn finnhub_key_is_saved_apart() {
        let s = StockSecrets::in_memory();
        s.save_finnhub("c1234abcd5678efgh9012").unwrap();
        assert_eq!(s.status().finnhub_hint, "saved, ends in ...9012");
        assert!(!s.status().alpaca_saved);
        s.remove_finnhub();
        assert!(!s.status().finnhub_saved);
    }

    #[test]
    fn email_check() {
        assert!(validate_email("name@example.com").is_ok());
        assert!(validate_email(" name@example.com ").is_ok());
        for bad in ["", "name", "name@", "@example.com", "a b@example.com", "a@@example.com", "a@example", "a@.com"] {
            assert!(validate_email(bad).is_err(), "{bad}");
        }
    }
}
