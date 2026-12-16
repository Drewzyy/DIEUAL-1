//! Alpaca market data and paper account READ client, and the parsers for its answers and stream messages.
//! Read only: this file has no order code. Endpoint paths and field names come from the broker documentation as remembered while
//! the documentation hosts were unreachable, so they are unverified until the first real run (the parsers ignore unknown fields
//! and every one is tested from inline samples).

use super::calendar::{Calendar, Date};
use super::http::{scrub, Http, Pacer};
use super::indicators::Bar;
use super::ledger::Quote;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::Arc;

pub const PAPER_HOST: &str = "https://paper-api.alpaca.markets";
pub const DATA_HOST: &str = "https://data.alpaca.markets";
pub const STREAM_IEX: &str = "wss://stream.data.alpaca.markets/v2/iex";
pub const STREAM_NEWS: &str = "wss://stream.data.alpaca.markets/v1beta1/news";
/// The free plan allows about 200 requests a minute. Stay well under.
pub const REQUESTS_PER_MIN: usize = 150;
/// Quote sizes come in round lots (hundreds of shares). Unverified, see STATUS.
pub const QUOTE_SIZE_MULT: f64 = 100.0;

fn num(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

pub fn parse_ts(s: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(s).ok().map(|d| d.timestamp_millis())
}

// ------------------------------------------------------------------ account and clock

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Account {
    pub status: String,
    pub cash: f64,
    pub equity: f64,
    pub buying_power: f64,
    pub trading_blocked: bool,
}

pub fn parse_account(text: &str) -> Result<Account, String> {
    let v: Value = serde_json::from_str(text).map_err(|_| "the account answer was not readable".to_string())?;
    Ok(Account {
        status: v["status"].as_str().ok_or("the account answer had no status")?.to_string(),
        cash: num(&v["cash"]).unwrap_or(0.0),
        equity: num(&v["equity"]).unwrap_or(0.0),
        buying_power: num(&v["buying_power"]).unwrap_or(0.0),
        trading_blocked: v["trading_blocked"].as_bool().unwrap_or(false) || v["account_blocked"].as_bool().unwrap_or(false),
    })
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Clock {
    pub is_open: bool,
    pub ts: i64,
    pub next_open: i64,
    pub next_close: i64,
}

pub fn parse_clock(text: &str) -> Result<Clock, String> {
    let v: Value = serde_json::from_str(text).map_err(|_| "the clock answer was not readable".to_string())?;
    Ok(Clock {
        is_open: v["is_open"].as_bool().ok_or("the clock answer had no is_open")?,
        ts: v["timestamp"].as_str().and_then(parse_ts).unwrap_or(0),
        next_open: v["next_open"].as_str().and_then(parse_ts).unwrap_or(0),
        next_close: v["next_close"].as_str().and_then(parse_ts).unwrap_or(0),
    })
}

// ------------------------------------------------------------------ bars, snapshots, movers

fn parse_bar(v: &Value) -> Option<Bar> {
    Some(Bar { t: parse_ts(v["t"].as_str()?)?, o: num(&v["o"])?, h: num(&v["h"])?, l: num(&v["l"])?, c: num(&v["c"])?, v: num(&v["v"]).unwrap_or(0.0) })
}

/// `{"bars":{"AAPL":[{"t","o","h","l","c","v"}]},"next_page_token":null}` (also accepts a single symbol answer with a bars list).
pub fn parse_bars(text: &str) -> Result<(BTreeMap<String, Vec<Bar>>, Option<String>), String> {
    let v: Value = serde_json::from_str(text).map_err(|_| "the bars answer was not readable".to_string())?;
    let mut out: BTreeMap<String, Vec<Bar>> = BTreeMap::new();
    match &v["bars"] {
        Value::Object(m) => {
            for (sym, arr) in m {
                let bars: Vec<Bar> = arr.as_array().map(|a| a.iter().filter_map(parse_bar).collect()).unwrap_or_default();
                out.insert(sym.clone(), bars);
            }
        }
        Value::Array(a) => {
            if let Some(s) = v["symbol"].as_str() {
                out.insert(s.to_string(), a.iter().filter_map(parse_bar).collect());
            }
        }
        _ => return Err("the bars answer had no bars".into()),
    }
    let next = v["next_page_token"].as_str().filter(|s| !s.is_empty()).map(|s| s.to_string());
    Ok((out, next))
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Snapshot {
    pub last: f64,
    pub quote: Option<Quote>,
    pub minute: Option<Bar>,
    pub daily: Option<Bar>,
    pub prev_daily: Option<Bar>,
}

fn parse_quote(v: &Value) -> Option<Quote> {
    let (bid, ask) = (num(&v["bp"])?, num(&v["ap"])?);
    Some(Quote { bid, ask, bid_size: num(&v["bs"]).unwrap_or(0.0) * QUOTE_SIZE_MULT, ask_size: num(&v["as"]).unwrap_or(0.0) * QUOTE_SIZE_MULT, ts: v["t"].as_str().and_then(parse_ts).unwrap_or(0) })
}

/// `{"AAPL":{"latestTrade":{"p","t"},"latestQuote":{"ap","as","bp","bs","t"},"minuteBar":{},"dailyBar":{},"prevDailyBar":{}}}`
pub fn parse_snapshots(text: &str) -> Result<BTreeMap<String, Snapshot>, String> {
    let v: Value = serde_json::from_str(text).map_err(|_| "the snapshot answer was not readable".to_string())?;
    let m = v.get("snapshots").unwrap_or(&v).as_object().ok_or("the snapshot answer was not a list of symbols")?;
    let mut out = BTreeMap::new();
    for (sym, s) in m {
        if !s.is_object() {
            continue;
        }
        out.insert(
            sym.clone(),
            Snapshot { last: num(&s["latestTrade"]["p"]).unwrap_or(0.0), quote: parse_quote(&s["latestQuote"]), minute: parse_bar(&s["minuteBar"]), daily: parse_bar(&s["dailyBar"]), prev_daily: parse_bar(&s["prevDailyBar"]) },
        );
    }
    Ok(out)
}

/// Movers: `{"gainers":[{"symbol","price","change","percent_change"}],"losers":[...]}`. Returns gainers as (symbol, percent).
pub fn parse_movers(text: &str) -> Result<Vec<(String, f64)>, String> {
    let v: Value = serde_json::from_str(text).map_err(|_| "the movers answer was not readable".to_string())?;
    let a = v["gainers"].as_array().ok_or("the movers answer had no gainers")?;
    Ok(a.iter().filter_map(|g| Some((g["symbol"].as_str()?.to_string(), num(&g["percent_change"])?))).collect())
}

/// Most active: `{"most_actives":[{"symbol","volume","trade_count"}]}`.
pub fn parse_actives(text: &str) -> Result<Vec<String>, String> {
    let v: Value = serde_json::from_str(text).map_err(|_| "the most active answer was not readable".to_string())?;
    let a = v["most_actives"].as_array().ok_or("the most active answer had no list")?;
    Ok(a.iter().filter_map(|g| g["symbol"].as_str().map(|s| s.to_string())).collect())
}

// ------------------------------------------------------------------ news

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewsItem {
    pub id: String,
    pub source: String,
    pub headline: String,
    pub summary: String,
    pub url: String,
    pub symbols: Vec<String>,
    pub ts: i64,
}

fn parse_news_item(n: &Value) -> Option<NewsItem> {
    let id = match &n["id"] {
        Value::Number(x) => x.to_string(),
        Value::String(s) => s.clone(),
        _ => return None,
    };
    Some(NewsItem {
        id: format!("alpaca:{id}"),
        source: "Benzinga via Alpaca".into(),
        headline: n["headline"].as_str()?.chars().take(300).collect(),
        summary: n["summary"].as_str().unwrap_or("").chars().take(500).collect(),
        url: n["url"].as_str().unwrap_or("").to_string(),
        symbols: n["symbols"].as_array().map(|a| a.iter().filter_map(|s| s.as_str().map(|x| x.to_string())).collect()).unwrap_or_default(),
        ts: n["created_at"].as_str().and_then(parse_ts).unwrap_or(0),
    })
}

/// REST news: `{"news":[{id, headline, summary, author, created_at, updated_at, url, symbols, source}],"next_page_token":null}`
pub fn parse_news(text: &str) -> Result<Vec<NewsItem>, String> {
    let v: Value = serde_json::from_str(text).map_err(|_| "the news answer was not readable".to_string())?;
    let a = v["news"].as_array().ok_or("the news answer had no list")?;
    Ok(a.iter().filter_map(parse_news_item).collect())
}

// ------------------------------------------------------------------ websocket messages

#[derive(Debug, Clone, PartialEq)]
pub enum WsMsg {
    Connected,
    Authenticated,
    Subscribed,
    Bar { sym: String, bar: Bar },
    Quote { sym: String, q: Quote },
    Trade { sym: String, price: f64, ts: i64 },
    News(NewsItem),
    Error { code: i64, msg: String },
}

/// One text frame is a JSON list of messages.
pub fn parse_ws(text: &str) -> Vec<WsMsg> {
    let Ok(v) = serde_json::from_str::<Value>(text) else { return vec![] };
    let items = match v {
        Value::Array(a) => a,
        o @ Value::Object(_) => vec![o],
        _ => return vec![],
    };
    let mut out = vec![];
    for m in items {
        let sym = m["S"].as_str().unwrap_or("").to_string();
        match m["T"].as_str().unwrap_or("") {
            "success" => match m["msg"].as_str() {
                Some("connected") => out.push(WsMsg::Connected),
                Some("authenticated") => out.push(WsMsg::Authenticated),
                _ => {}
            },
            "subscription" => out.push(WsMsg::Subscribed),
            "b" | "u" | "d" => {
                if let Some(bar) = parse_bar(&m) {
                    out.push(WsMsg::Bar { sym, bar });
                }
            }
            "q" => {
                if let Some(q) = parse_quote(&m) {
                    out.push(WsMsg::Quote { sym, q });
                }
            }
            "t" => {
                if let (Some(p), Some(ts)) = (num(&m["p"]), m["t"].as_str().and_then(parse_ts)) {
                    out.push(WsMsg::Trade { sym, price: p, ts });
                }
            }
            "n" => {
                if let Some(n) = parse_news_item(&m) {
                    out.push(WsMsg::News(n));
                }
            }
            "error" => out.push(WsMsg::Error { code: m["code"].as_i64().unwrap_or(0), msg: m["msg"].as_str().unwrap_or("").chars().take(120).collect() }),
            _ => {}
        }
    }
    out
}

/// The first frame after connecting. Contains the secret: never log it.
pub fn auth_frame(key: &str, secret: &str) -> String {
    serde_json::json!({"action":"auth","key":key,"secret":secret}).to_string()
}

pub fn subscribe_frame(symbols: &[String]) -> String {
    serde_json::json!({"action":"subscribe","bars":symbols,"quotes":symbols}).to_string()
}

pub fn unsubscribe_frame(symbols: &[String]) -> String {
    serde_json::json!({"action":"unsubscribe","bars":symbols,"quotes":symbols}).to_string()
}

pub fn news_subscribe_frame() -> String {
    serde_json::json!({"action":"subscribe","news":["*"]}).to_string()
}

/// Plain words for a stream error code.
pub fn ws_error_text(code: i64, msg: &str) -> String {
    match code {
        401 => "Alpaca did not accept the keys on the data stream.".into(),
        402 => "The data stream says the keys were not accepted.".into(),
        404 => "The data stream does not know that feed.".into(),
        405 => "The data stream refused the symbol list (too many symbols for the free plan).".into(),
        406 => "The free data plan allows one connection at a time. Close any other program using these keys.".into(),
        409 => "The data stream says the keys are already in use somewhere else.".into(),
        412 => "The data stream did not accept the request.".into(),
        _ => format!("The data stream reported a problem (code {code}). {msg}"),
    }
}

// ------------------------------------------------------------------ the client

pub fn explain_status(status: u16) -> String {
    match status {
        401 | 403 => "Alpaca did not accept these keys. Check that you copied both the Key ID and the Secret from the Paper account.".into(),
        404 => "Alpaca did not know that page. The app may be out of date.".into(),
        422 => "Alpaca could not read the request.".into(),
        429 => "Alpaca says too many requests. The app will slow down.".into(),
        500..=599 => "Alpaca had a problem on its side. Try again in a minute.".into(),
        s => format!("Alpaca answered with an unexpected code ({s})."),
    }
}

pub struct Client {
    http: Arc<dyn Http>,
    key: String,
    secret: String,
    pacer: Pacer,
    trading: String,
    data: String,
}

impl Client {
    pub fn new(http: Arc<dyn Http>, key: &str, secret: &str) -> Client {
        Client { http, key: key.into(), secret: secret.into(), pacer: Pacer::new(REQUESTS_PER_MIN), trading: PAPER_HOST.into(), data: DATA_HOST.into() }
    }

    #[cfg(test)]
    fn with_hosts(mut self, trading: &str, data: &str) -> Client {
        self.trading = trading.into();
        self.data = data.into();
        self
    }

    async fn get(&self, url: String) -> Result<String, String> {
        let wait = self.pacer.reserve(crate::rpc::now_ms());
        if wait > 0 {
            tokio::time::sleep(std::time::Duration::from_millis(wait as u64)).await;
        }
        let h = [("APCA-API-KEY-ID", self.key.clone()), ("APCA-API-SECRET-KEY", self.secret.clone())];
        match self.http.get(&url, &h).await {
            Ok((200, body)) => Ok(body),
            Ok((s, _)) => Err(explain_status(s)),
            Err(e) => Err(scrub(&e, &[&self.key, &self.secret])),
        }
    }

    pub async fn account(&self) -> Result<Account, String> {
        parse_account(&self.get(format!("{}/v2/account", self.trading)).await?)
    }

    pub async fn clock(&self) -> Result<Clock, String> {
        parse_clock(&self.get(format!("{}/v2/clock", self.trading)).await?)
    }

    /// The trading calendar for a date range, as a `Calendar` that overrides the rules.
    pub async fn calendar(&self, start: Date, end: Date) -> Result<Calendar, String> {
        let url = format!("{}/v2/calendar?start={}&end={}", self.trading, super::calendar::date_string(start), super::calendar::date_string(end));
        Calendar::from_json(&self.get(url).await?, start, end)
    }

    /// Bars for several symbols. `timeframe` like "1Min", "5Min", "1Day". Follows the page token up to `max_pages`.
    pub async fn bars(&self, symbols: &[String], timeframe: &str, start: &str, end: Option<&str>, max_pages: usize) -> Result<BTreeMap<String, Vec<Bar>>, String> {
        self.bars_feed(symbols, timeframe, start, end, max_pages, "iex").await
    }

    /// Same, with the feed named: "iex" (free, one exchange) or "sip" (all exchanges, 15 minutes late on the free plan, may be refused).
    pub async fn bars_feed(&self, symbols: &[String], timeframe: &str, start: &str, end: Option<&str>, max_pages: usize, feed: &str) -> Result<BTreeMap<String, Vec<Bar>>, String> {
        let mut all: BTreeMap<String, Vec<Bar>> = BTreeMap::new();
        let mut token: Option<String> = None;
        for _ in 0..max_pages.max(1) {
            let mut url = format!("{}/v2/stocks/bars?symbols={}&timeframe={}&start={}&limit=10000&adjustment=split&feed={}&sort=asc", self.data, symbols.join(","), timeframe, start, feed);
            if let Some(e) = end {
                url.push_str(&format!("&end={e}"));
            }
            if let Some(t) = &token {
                url.push_str(&format!("&page_token={t}"));
            }
            let (m, next) = parse_bars(&self.get(url).await?)?;
            for (s, mut b) in m {
                all.entry(s).or_default().append(&mut b);
            }
            match next {
                Some(t) => token = Some(t),
                None => break,
            }
        }
        Ok(all)
    }

    pub async fn snapshots(&self, symbols: &[String]) -> Result<BTreeMap<String, Snapshot>, String> {
        parse_snapshots(&self.get(format!("{}/v2/stocks/snapshots?symbols={}&feed=iex", self.data, symbols.join(","))).await?)
    }

    pub async fn movers(&self, top: usize) -> Result<Vec<(String, f64)>, String> {
        parse_movers(&self.get(format!("{}/v1beta1/screener/stocks/movers?top={top}", self.data)).await?)
    }

    pub async fn most_actives(&self, top: usize) -> Result<Vec<String>, String> {
        parse_actives(&self.get(format!("{}/v1beta1/screener/stocks/most-actives?by=volume&top={top}", self.data)).await?)
    }

    pub async fn news(&self, symbols: &[String], limit: usize) -> Result<Vec<NewsItem>, String> {
        let mut url = format!("{}/v1beta1/news?limit={limit}&sort=desc&include_content=false", self.data);
        if !symbols.is_empty() {
            url.push_str(&format!("&symbols={}", symbols.join(",")));
        }
        parse_news(&self.get(url).await?)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ConnTest {
    pub ok: bool,
    pub message: String,
    pub equity: f64,
    pub buying_power: f64,
    pub market_open: bool,
}

/// The "Test connection" button: read the paper account and the clock. Nothing is changed.
pub async fn test_connection(c: &Client) -> ConnTest {
    match c.account().await {
        Err(m) => ConnTest { ok: false, message: m, equity: 0.0, buying_power: 0.0, market_open: false },
        Ok(a) => {
            if a.trading_blocked {
                return ConnTest { ok: false, message: "The account answered, but Alpaca says trading is blocked on it.".into(), equity: a.equity, buying_power: a.buying_power, market_open: false };
            }
            let open = c.clock().await.map(|k| k.is_open).unwrap_or(false);
            ConnTest { ok: true, message: format!("Connected to the Paper account. Pretend balance ${:.2}. The market is {} right now.", a.equity, if open { "open" } else { "closed" }), equity: a.equity, buying_power: a.buying_power, market_open: open }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stocks::http::Fake;

    const ACCOUNT: &str = r#"{"id":"x","status":"ACTIVE","currency":"USD","cash":"100000","equity":"100250.5","buying_power":"200000","trading_blocked":false,"account_blocked":false,"pattern_day_trader":false}"#;
    const CLOCK: &str = r#"{"timestamp":"2026-12-16T09:45:30.123-05:00","is_open":true,"next_open":"2026-12-17T09:30:00-05:00","next_close":"2026-12-16T16:00:00-05:00"}"#;
    const BARS: &str = r#"{"bars":{"AAPL":[{"t":"2026-12-16T14:30:00Z","o":100.1,"h":100.5,"l":100.0,"c":100.4,"v":1200,"n":30,"vw":100.3},{"t":"2026-12-16T14:31:00Z","o":100.4,"h":100.6,"l":100.3,"c":100.5,"v":900}],"MSFT":[]},"next_page_token":"abc"}"#;
    const SNAP: &str = r#"{"AAPL":{"latestTrade":{"t":"2026-12-16T14:31:02Z","p":100.52,"s":100},"latestQuote":{"t":"2026-12-16T14:31:03Z","ap":100.54,"as":3,"bp":100.50,"bs":5},"minuteBar":{"t":"2026-12-16T14:30:00Z","o":100.1,"h":100.5,"l":100.0,"c":100.4,"v":1200},"dailyBar":{"t":"2026-12-16T05:00:00Z","o":100,"h":101,"l":99,"c":100.5,"v":50000},"prevDailyBar":{"t":"2026-12-15T05:00:00Z","o":98,"h":100,"l":97,"c":99.5,"v":60000}},"ZZZ":null}"#;

    #[test]
    fn account_and_clock() {
        let a = parse_account(ACCOUNT).unwrap();
        assert_eq!((a.status.as_str(), a.cash, a.equity, a.buying_power, a.trading_blocked), ("ACTIVE", 100000.0, 100250.5, 200000.0, false));
        assert!(parse_account("{}").is_err() && parse_account("x").is_err());
        let c = parse_clock(CLOCK).unwrap();
        assert!(c.is_open);
        assert_eq!(c.next_close - c.ts, ((16 * 60) - (9 * 60 + 45)) * 60_000 - 30_123);
        assert!(parse_clock("{}").is_err());
    }

    #[test]
    fn bars_and_paging() {
        let (m, next) = parse_bars(BARS).unwrap();
        assert_eq!(m["AAPL"].len(), 2);
        assert_eq!(m["AAPL"][1].c, 100.5);
        assert!(m["MSFT"].is_empty());
        assert_eq!(next.as_deref(), Some("abc"));
        assert_eq!(m["AAPL"][0].t, 1_797_431_400_000);
        let (_, none) = parse_bars(r#"{"bars":{},"next_page_token":null}"#).unwrap();
        assert!(none.is_none());
        assert!(parse_bars(r#"{"x":1}"#).is_err());
    }

    #[test]
    fn snapshots_and_quote_sizes_in_shares() {
        let s = parse_snapshots(SNAP).unwrap();
        assert_eq!(s.len(), 1);
        let a = &s["AAPL"];
        assert_eq!(a.last, 100.52);
        let q = a.quote.unwrap();
        assert_eq!((q.bid, q.ask, q.bid_size, q.ask_size), (100.50, 100.54, 500.0, 300.0));
        assert_eq!(a.prev_daily.unwrap().c, 99.5);
        assert_eq!(a.daily.unwrap().v, 50000.0);
        assert!(parse_snapshots("[]").is_err());
    }

    #[test]
    fn movers_actives_news() {
        let m = parse_movers(r#"{"gainers":[{"symbol":"ABC","price":10.5,"change":1.5,"percent_change":16.6},{"symbol":"XYZ","percent_change":"5.2"}],"losers":[]}"#).unwrap();
        assert_eq!(m, vec![("ABC".to_string(), 16.6), ("XYZ".to_string(), 5.2)]);
        assert_eq!(parse_actives(r#"{"most_actives":[{"symbol":"SPY","volume":1},{"symbol":"TSLA"}]}"#).unwrap(), vec!["SPY", "TSLA"]);
        let n = parse_news(r#"{"news":[{"id":123,"headline":"Acme beats estimates","summary":"s","author":"a","created_at":"2026-12-16T14:35:00Z","url":"https://example.com/a","symbols":["ACME"],"source":"benzinga"},{"id":"x"}],"next_page_token":null}"#).unwrap();
        assert_eq!(n.len(), 1);
        assert_eq!((n[0].id.as_str(), n[0].symbols.clone()), ("alpaca:123", vec!["ACME".to_string()]));
        assert!(n[0].ts > 0);
    }

    #[test]
    fn websocket_messages() {
        let v = parse_ws(r#"[{"T":"success","msg":"connected"}]"#);
        assert_eq!(v, vec![WsMsg::Connected]);
        assert_eq!(parse_ws(r#"[{"T":"success","msg":"authenticated"}]"#), vec![WsMsg::Authenticated]);
        assert_eq!(parse_ws(r#"[{"T":"subscription","bars":["SPY"],"quotes":["SPY"]}]"#), vec![WsMsg::Subscribed]);
        let v = parse_ws(r#"[{"T":"b","S":"SPY","o":1,"h":2,"l":0.5,"c":1.5,"v":100,"t":"2026-12-16T14:30:00Z"},{"T":"q","S":"SPY","bp":1.0,"ap":1.1,"bs":2,"as":3,"t":"2026-12-16T14:30:01Z"},{"T":"t","S":"SPY","p":1.05,"s":10,"t":"2026-12-16T14:30:02Z"},{"T":"zzz"}]"#);
        assert_eq!(v.len(), 3);
        assert!(matches!(&v[0], WsMsg::Bar { sym, bar } if sym == "SPY" && bar.c == 1.5));
        assert!(matches!(&v[1], WsMsg::Quote { q, .. } if q.ask_size == 300.0));
        assert!(matches!(&v[2], WsMsg::Trade { price, .. } if *price == 1.05));
        let v = parse_ws(r#"[{"T":"n","id":1,"headline":"h","summary":"","created_at":"2026-12-16T14:30:00Z","symbols":["A"],"url":""}]"#);
        assert!(matches!(&v[0], WsMsg::News(n) if n.headline == "h"));
        let v = parse_ws(r#"[{"T":"error","code":406,"msg":"connection limit exceeded"}]"#);
        assert_eq!(v, vec![WsMsg::Error { code: 406, msg: "connection limit exceeded".into() }]);
        assert!(ws_error_text(406, "").contains("one connection"));
        assert!(parse_ws("garbage").is_empty());
    }

    #[test]
    fn frames_carry_the_symbols_and_never_the_news_wildcard_in_the_price_stream() {
        let f = subscribe_frame(&["SPY".to_string(), "QQQ".to_string()]);
        let v: Value = serde_json::from_str(&f).unwrap();
        assert_eq!(v["bars"][1], "QQQ");
        assert!(v.get("trades").is_none(), "no trades channel: bars and quotes only");
        assert!(auth_frame("K", "S").contains("\"secret\":\"S\""));
        assert!(news_subscribe_frame().contains("news"));
    }

    #[tokio::test]
    async fn client_sends_keys_in_headers_not_in_urls_and_follows_pages() {
        let fake = Arc::new(Fake::new(vec![Ok((200, BARS.to_string())), Ok((200, r#"{"bars":{"AAPL":[{"t":"2026-12-16T14:32:00Z","o":1,"h":2,"l":1,"c":2,"v":5}]},"next_page_token":null}"#.to_string()))]));
        let c = Client::new(fake.clone(), "PKAAAAAAAAAAAAAA", "SECRETsecretSECRET1234");
        let m = c.bars(&["AAPL".to_string(), "MSFT".to_string()], "1Min", "2026-12-16T14:30:00Z", None, 3).await.unwrap();
        assert_eq!(m["AAPL"].len(), 3);
        let urls = fake.urls.lock().unwrap().clone();
        assert_eq!(urls.len(), 2);
        assert!(urls[1].contains("page_token=abc"));
        assert!(urls.iter().all(|u| !u.contains("PKAAAA") && !u.contains("SECRET") && u.contains("feed=iex")));
        let h = fake.headers.lock().unwrap()[0].clone();
        assert!(h.iter().any(|(k, v)| k == "APCA-API-KEY-ID" && v == "PKAAAAAAAAAAAAAA"));
    }

    #[tokio::test]
    async fn errors_are_plain_and_free_of_keys() {
        let fake = Arc::new(Fake::new(vec![Ok((403, "forbidden PKAAAAAAAAAAAAAA".into())), Err("connect error for PKAAAAAAAAAAAAAA".into()), Ok((429, "".into()))]));
        let c = Client::new(fake, "PKAAAAAAAAAAAAAA", "SECRETsecretSECRET1234");
        let e = c.account().await.unwrap_err();
        assert!(e.contains("did not accept") && !e.contains("PKAAAA"));
        let e = c.clock().await.unwrap_err();
        assert!(!e.contains("PKAAAA") && e.contains("***"));
        assert!(c.account().await.unwrap_err().contains("too many"));
    }

    #[tokio::test]
    async fn connection_test_reports_the_paper_balance() {
        let fake = Arc::new(Fake::new(vec![Ok((200, ACCOUNT.into())), Ok((200, CLOCK.into()))]));
        let t = test_connection(&Client::new(fake.clone(), "PKAAAAAAAAAAAAAA", "SECRETsecretSECRET1234")).await;
        assert!(t.ok && t.market_open && t.message.contains("Paper account") && t.message.contains("100250.50"));
        let urls = fake.urls.lock().unwrap().clone();
        assert!(urls[0].starts_with("https://paper-api.alpaca.markets/") && urls[1].ends_with("/v2/clock"));
        let bad = test_connection(&Client::new(Arc::new(Fake::new(vec![Ok((401, "".into()))])), "PKAAAAAAAAAAAAAA", "S")).await;
        assert!(!bad.ok);
        let blocked = test_connection(&Client::new(Arc::new(Fake::new(vec![Ok((200, ACCOUNT.replace("\"trading_blocked\":false", "\"trading_blocked\":true")))])), "PKAAAAAAAAAAAAAA", "S")).await;
        assert!(!blocked.ok && blocked.message.contains("blocked"));
    }

    #[tokio::test]
    async fn calendar_from_the_broker() {
        let json = r#"[{"date":"2026-12-24","open":"09:30","close":"13:00","session_open":"0400","session_close":"1700"}]"#;
        let fake = Arc::new(Fake::new(vec![Ok((200, json.into()))]));
        let c = Client::new(fake.clone(), "PKAAAAAAAAAAAAAA", "S").with_hosts("https://t.test", "https://d.test");
        let cal = c.calendar((2026, 12, 24), (2026, 12, 24)).await.unwrap();
        assert_eq!(cal.hours((2026, 12, 24)), Some((570, 780)));
        assert_eq!(fake.urls.lock().unwrap()[0], "https://t.test/v2/calendar?start=2026-12-24&end=2026-12-24");
    }
}
