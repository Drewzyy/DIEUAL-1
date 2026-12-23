# US stock day-trading mode: research and plan

Researched 2026-12-16 using web search only. In this research session the sites docs.alpaca.markets, finra.org, federalregister.gov and developer.webull.com could not be fetched (network allowlist), so every fact below comes from search-result snippets, not from reading the primary page. Items are tagged:

- **[V]** seen on a primary or near-primary source in search results
- **[S]** secondary source only (blog, aggregator, vendor comparison)
- **[U]** unverified or from general knowledge; check before relying on it

Nothing here is financial advice. Day trading loses money for most people. The edge numbers in section 5 are mostly gross, before realistic costs.

---

## 1. Brokers and data sources

| Service | Paper? | Live? | Cost | Real-time WebSocket | Auth | ToS / automation | Fit |
|---|---|---|---|---|---|---|---|
| **Alpaca** | Yes, free, separate paper keys, `paper-api.alpaca.markets` [V] | Yes, US stocks and ETFs, $0 commission [S] | Data plan Basic $0 (real-time IEX only, or 15-min delayed SIP); Algo Trader Plus $99/mo (full SIP) [V] | Yes. Basic: 30 symbols, 1 stream connection [S]. Plus: unlimited symbols [S] | API key id + secret (header) [V] | Built for automation; API trading is the product [V] | Primary |
| **Interactive Brokers** (TWS API / Client Portal Web API) | Yes, separate paper account [V] | Yes | API free; real-time data needs paid subscriptions, charged per username, API data counts as "off-platform" [V]. Example of $5/mo for one feed is from a blog [S] | Yes | TWS/Gateway must be running locally (TWS API); Web API uses OAuth 2.0 per IBKR docs, though other sources say it also needs a gateway [V/S conflict] | Allowed | Powerful but heavy for a non-technical user |
| **Tradier** | Yes, sandbox with delayed data, tokens are per environment [V] | Yes, needs a Tradier brokerage account | API access included with account; "Lite" described as free [V]; paid tiers [U] | Yes (HTTP and WebSocket streaming, stream.tradier.com) [V] | Bearer token | Allowed | Good backup option; numeric rate limits not confirmed [U]. Docs say limits return HTTP 400, not 429 [S] |
| **Schwab Trader API** | No official paper mode found (paperMoney is a separate product) [S] | Yes, own account only ("Individual" product) | Free | Streamer exists [U] | OAuth 2.0; two-step manual approval (developer account, then app) [S]; refresh tokens expire about weekly [U] | Allowed for own account | Rejected: manual approval, weekly re-login, no paper |
| **Webull OpenAPI (US)** | Sandbox with separate keys, auto-approved within minutes per a guide [S]; QuantConnect says no paper support (likely outdated) [S] | Yes, needs a Webull US brokerage account and an application | Free | Market-data streaming [U] | App key + secret | Allowed under their OpenAPI terms [U] | Possible later venue. Regional doc pages disagree on rate limits (for example Place Order 600 per 60s on the global page, 15/s on the HK page) [S] |
| **Robinhood** | No | Official **Crypto** Trading API only [V]. In May 2026 Robinhood launched a beta "Agentic Trading" feature letting external AI agents place stock trades within user-set limits [S: news articles]. It is an agent-permission product, not a general stock API, and one commentator says it has no paper mode [S] | n/a | n/a | n/a | Unofficial libraries (robin_stocks and similar) use private endpoints and require your password; account-risk and ToS problem | Not supported. Do not use unofficial wrappers |
| **TradingView** | Has its own paper account (not an API) | No public trading API [U] | Webhook alerts need a paid plan (Essential or higher, 2FA on; free plan has none) [S, sources disagree on the minimum tier] | Charting library / widgets only [U] | n/a | Alerts can POST to a URL, which would need a public endpoint | Use only as optional external alert source, not core. Embedding their widget in the UI is a possible later nicety (licensing [U]) |
| **Massive (formerly Polygon.io)** | n/a (data only) | n/a | Free tier about 5 calls/min [S, conflicting]; Starter about $29/mo delayed; real-time WebSocket appears to need about $199/mo tier [S] | Paid only | API key | Fine | Too costly for real-time; free tier is enough only for end-of-day or reference data |
| **Finnhub** | n/a | n/a | Free: 60 calls/min [S], WebSocket 50 symbols [S]; candles are premium-only [S] | Yes on free (trades) | API key (token) | Fine | News and company-event backup; not a price source |
| **Alpha Vantage** | n/a | n/a | Free about 25 requests/day, 15-min delay, no streaming [S, attribution weak] | No | API key | Fine | Not useful for intraday |
| **Yahoo (yfinance, unofficial)** | n/a | n/a | Free | No | None | Unofficial; yfinance README says personal use and research/education only, not endorsed by Yahoo; Yahoo can change or block it [V for the README, S for Yahoo's terms] | Last-resort fallback for end-of-day data only |

### Recommendation: Alpaca as primary, for these reasons

1. It is the only option here with all of: free paper account on the same API as live, official API-first design, simple API-key auth (easy to store in the OS keychain, no OAuth dance, no gateway process), free real-time (IEX) data and WebSocket, and a built-in free news feed (Benzinga) [V].
2. Paper and live use the same code path; only the base URL and keys change. That matches this app's paper-first, gated-live design.
3. It already implemented the post-PDT-rule intraday margin framework in production (see section 2) [V].
4. Limits to be honest about: the free IEX feed covers only a small share of US volume (IEX is a single exchange), so volume, VWAP and relative-volume numbers are lower than consolidated numbers and prices can differ slightly from NBBO [U for the exact share; the IEX-only fact is V]. Free WebSocket is capped at 30 symbols [S], so the app must pick a watchlist of at most 30 names. The SIP upgrade is $99/mo [V]; do not buy it until paper results justify it. Alpaca's trading endpoints are rate limited at about 200 requests/min per account [S].

Alpaca ToS notes: Alpaca is a US-regulated broker-dealer; you need to open and fund an account for live trading, identity verification applies, and US residents are fine. Paper accounts need only an email signup [V: "paper trading is free and available to all Alpaca users"]. No minimum deposit is stated in what I found [U].

Backup venue: Tradier (sandbox plus live, streaming) is the second choice if Alpaca is ever unsuitable. IBKR is the choice only if the user later wants options/futures and accepts running Gateway.

Sources:
- Alpaca Trading API overview: https://docs.alpaca.markets/us/docs/trading-api
- Alpaca market data plans: https://docs.alpaca.markets/us/docs/about-market-data-api
- Alpaca paper trading intro: https://alpaca.markets/blog/paper-trading-api
- Alpaca rate limits profile (third party): https://apis.io/rate-limits/alpaca-markets/alpaca-markets-rate-limits/
- Tradier docs: https://docs.tradier.com/ and https://docs.tradier.com/docs/streaming-data
- IBKR API solutions: https://investors.interactivebrokers.com/en/trading/ib-api.php and market-data FAQ https://www.interactivebrokers.com/support/faq/articles/api-614720743
- Schwab approval process (third party): https://blog.traderspost.io/article/thinkorswim-api
- Webull OpenAPI: https://developer.webull.com/apis/docs/trade-api/overview
- Robinhood Crypto API: https://robinhood.com/us/en/support/articles/crypto-api/ ; agentic trading coverage: https://www.eweek.com/news/robinhood-ai-agents-trading-stock/ and https://robinhood.com/us/en/careers/blog/the-day-we-let-agents-trade/
- TradingView webhooks: https://www.tradingview.com/support/solutions/43000529348-how-to-configure-webhook-alerts/ ; plan comparison https://crosstrade.io/blog/tradingview-plan-for-webhook-alerts
- Massive/Polygon: https://massive.com/blog/tag/announcement ; Finnhub limits: https://github.com/Finnhub-Stock-API/finnhub-js/issues/2
- yfinance legal notice: https://raw.githubusercontent.com/ranaroussi/yfinance/main/README.md

---

## 2. Rules that constrain day trading

### Pattern Day Trader rule: changed in 2026 [V]
- Old rule: 4 or more day trades in 5 business days in a margin account made you a "pattern day trader" and required $25,000 minimum equity. Sources differ on whether Alpaca's wording is "3 in 5" or "4 in 5"; the legacy FINRA wording is "four or more in five" [S conflict].
- FINRA Regulatory Notice 26-10 (published 2026-04-20) says FINRA adopted new intraday margin standards that replace the day-trade-count test and the $25,000 minimum in their entirety [V]. The SEC approved SR-FINRA-2025-017 on 2026-04-14 (one law-firm alert says 04-15) [V/S]. Effective date 2026-06-04; firms may phase in until 2027-10-20 [S].
- New model: no "PDT" label. FINRA Rule 4210 now tests for an "intraday margin deficit" after margin-reducing trades, alongside normal Reg T and maintenance margin. Secondary summaries mention a 15-business-day window to satisfy a deficit, a 90-day trading restriction for a pattern of unmet deficits, and a de minimis threshold of 5% of equity or $1,000 [S, single source, unverified]. A $2,000 minimum equity for a margin account is repeated by several secondary sources and E*TRADE; I did not see it in the rule text [S].
- Alpaca: says the PDT designation and the $25,000 requirement are removed from its platform, PDT and day-trading-buying-power API fields are deprecated and scheduled for removal on 2026-07-06 [V: Alpaca docs and changelog]. The app must therefore not rely on `pattern_day_trader` or `daytrade_count` fields; read buying power and margin state from the account endpoint instead.
- Practical effect for this app: the small account (under $25k) can now day trade without a hard 3-per-week cap, but only if the broker has the account on margin and the intraday margin deficit stays inside limits. A cash account is not affected by this rule but has its own limits below.
- Source pages: https://www.finra.org/rules-guidance/notices/26-10 , https://docs.alpaca.markets/docs/understanding-finras-new-intraday-margin-rule-and-the-end-of-pdt , https://alpaca.markets/blog/finra-retires-the-pdt-rule-introducing-alpacas-new-intraday-margin-framework/ , https://www.acaglobal.com/industry-insights/finra-ends-the-pattern-day-trader-rule/

### Cash accounts, settlement, good-faith [U: general knowledge, not re-verified this session]
- US stocks settle T+1 since 2024-05-28. In a cash account you can only spend settled funds; selling a stock and using the proceeds before they settle can create a good-faith violation, and repeated violations lead to a 90-day restriction (rules vary by broker).
- Design consequence: for a cash account the app must track settled cash and refuse a buy that would use unsettled funds, or the user should use a margin account (no leverage use needed).

### Short selling [U]
- Shorting needs a margin account and available borrow; hard-to-borrow stocks may be unavailable or costly. The Reg SHO alternative uptick rule (Rule 201) restricts shorting a stock after it falls 10% in a day. Recommendation: **long-only in v1**; shorting is a later phase.

### Market hours, extended hours, halts [U unless noted]
- Regular session 9:30 to 16:00 America/New_York; early close 13:00 on some days; holidays closed. Extended hours: pre-market from 4:00, after-hours to 20:00 at most brokers. Alpaca extended-hours orders must be limit orders with `extended_hours=true` and day time-in-force [U]. Use Alpaca's calendar/clock endpoints for the schedule instead of hard-coding.
- Spreads are wider and volume thin in extended hours. v1 trades regular hours only; pre-market is used for scanning (pre-market high/low, gap size).
- Limit-Up/Limit-Down (LULD) pauses and news halts can freeze a stock for 5+ minutes; stops cannot execute during a halt, and prices can gap through stops on reopening. The engine must treat "no quote/trade for N seconds" as halted and mark paper exits conservatively (fill at first post-halt price, not the stop).

### Wash sales and taxes [U, general information, not tax advice]
- Short-term capital gains (held one year or less) are taxed as ordinary income. Wash-sale rule: a loss is disallowed if you buy the same or a substantially identical security within 30 days before or after the sale; day traders trade the same names repeatedly, so this will apply often. The broker issues Form 1099-B. A trader tax status (mark-to-market election) exists but has strict requirements. Paper trades are not taxable. Tell the user to consult a tax professional before live trading.

### Fees on stock trades [V for Section 31, partial for TAF]
- Commission: $0 at Alpaca [S].
- SEC Section 31 fee, sells only: $20.60 per million dollars of sales, effective 2026-04-04 (was $0.00 before) [V: SEC fee rate advisory https://www.sec.gov/rules-regulations/fee-rate-advisories/2026-2 ]. It resets when a new appropriation takes effect, so make it a config value.
- FINRA Trading Activity Fee (TAF), sells only: a consumer page lists $0.000195 per share with a maximum of $9.79 per trade [S, unconfirmed]; a FINRA filing proposed pausing TAF from 2026-10-01 to 2026-12-31 and resuming 2027-01-01, approval status unknown [S: https://www.finra.org/sites/default/files/2026-09/SR-FINRA-2026-021.pdf]. Make it a config value; the effect is tiny on small orders.
- Real cost is slippage and spread, not fees (section 5).

---

## 3. Free news feeds

| Feed | Details | Notes |
|---|---|---|
| **Alpaca News API (Benzinga)** | REST history back to 2015; real-time WebSocket `wss://stream.data.alpaca.markets/v1beta1/news`; same key as market data; roughly 600 to 900 headlines/day real-time [V: https://docs.alpaca.markets/us/docs/streaming-real-time-news ] | Free on Basic plan for real-time [S]; whether Basic limits historical news depth is unconfirmed [U]. Only source, Benzinga |
| **Finnhub** | `company-news` and `general news` endpoints; free key, 60 calls/min [S] | Company news endpoint not confirmed in what I found [U]. Use as a second source and for earnings calendar [U] |
| **SEC EDGAR** | 8-K filings (material events), 10 requests/second maximum, must send a descriptive User-Agent with contact info or you get blocked [V: https://www.sec.gov/developer ]. RSS exists for EDGAR searches; I did not confirm a dedicated 8-K "current events" feed URL [U] | Use `data.sec.gov` / `www.sec.gov` poll every 1 to 5 minutes for the watchlist's tickers. The user must enter their own email for the User-Agent; do not hard-code one |
| RSS (Yahoo Finance headlines, MarketWatch, company IR pages) | Free | Terms vary; unofficial; headline text only. Optional, low priority |

### Scoring headlines (no hype, auditable)
Mirror the app's existing rule: every number must come from recorded data.
1. Keyword lexicon per category with fixed weights, stored in config: earnings beat/miss, guidance raise/cut, FDA/trial result, merger/acquisition, upgrade/downgrade, offering/dilution (negative), going concern/bankruptcy (negative), SEC investigation (negative), contract win. Output a sentiment sign and a catalyst class.
2. Freshness: score decays with age; a headline older than 30 minutes at market open counts as already priced.
3. Confirmation: the news only counts if price/volume confirms (relative volume above a threshold and price moving in the headline's direction within a few minutes). Headline alone never triggers a trade.
4. Risk flags: 8-K item for offering/dilution, trading halt, and "reverse split" block entries on small caps.
5. Log the headline, score, and what price did next 5/15/60 minutes so the learning loop can test whether each keyword class actually predicts moves. Evidence from the literature: news and sentiment drift exists but is mostly captured within seconds to minutes by professional feeds; a free delayed feed has little edge [U].
6. An LLM-based sentiment scorer is optional later; keep it out of v1 (cost, non-determinism).

---

## 4. Which stocks to day trade: pick a universe by rules, not "the best stock"

There is no single best stock. Rank candidates daily with measurable filters and let the paper lanes show which actually pay.

**Core filters (evidence-based; thresholds are starting values to be tuned in paper mode)** [thresholds U]
- Price above $5 (avoids penny-stock spreads and manipulation) and below about $500 for small accounts.
- Average daily volume of at least 1 million shares and average dollar volume of at least $20 million.
- Spread under about 0.1% of price (or 2 cents) at time of entry; measure from the live quote.
- Relative volume (volume so far today versus the same time of day averaged over 10 to 20 days) of 1.5 or more; Zarattini and Aziz use 1.0 or more with a top-20 ranking of "stocks in play" (see section 5) [V for their selection concept].
- ATR(14) on daily bars at least about 1% of price, so there is enough movement to cover costs.
- Float: for gap-and-go strategies, lower float (under about 50M shares) moves more but is riskier; exclude under about 5M float and any halt-prone name. Float data is not in Alpaca's free API [U]; Finnhub or a paid source would be needed. In v1 skip float and use volume and spread as proxies.
- Gap: pre-market gap of 2% or more versus prior close with a catalyst is the gap-and-go candidate list.
- Exclude: earnings announced today for non-news strategies, ETNs/leveraged products unless chosen, anything flagged halted or under a reverse-split event.

**Typical always-liquid names for a v1 watchlist (30-symbol WebSocket cap)** [U: widely known high-volume tickers; verify liquidity at runtime]
- ETFs: SPY, QQQ, IWM, DIA, XLF, XLK, XLE, SMH.
- Mega caps: AAPL, MSFT, NVDA, AMZN, META, GOOGL, TSLA, AMD, AVGO, NFLX, JPM, BAC.
- Plus up to about 10 daily-scanned names (top gappers / highest relative volume from a 4:00 to 9:25 pre-market scan, using REST snapshots for a broader list since the stream is capped).

Why not chase tiny gappers: wide spreads, halts, and short-borrow issues make paper fills unrealistically good compared with real fills. The paper simulator must charge a wider spread for those names.

---

## 5. Strategies with real evidence, and honest expectations

General caution: published backtests are usually gross of costs and are in-sample; most retail day traders lose money [U general knowledge; e.g. Barber, Lee, Liu, Odean on Taiwan day traders, https://www.sciencedirect.com/science/article/pii/S1386418108000191 — not re-verified]. Use these as hypotheses for the paper lanes, not promises.

1. **Opening Range Breakout (ORB) on "stocks in play"**: Zarattini, Barbon, Aziz, "A Profitable Day Trading Strategy For The U.S. Equity Market" (earlier title "Can Day Trading Really Be Profitable?", SSRN 4416622) [V: https://papers.ssrn.com/abstract=4416622 ]. Rules: take the first 5-minute range, buy a break above the high (short below the low), stop at the other side of the range or a fraction of ATR, exit at the close; restrict to the 20 highest relative-volume stocks of the day. The paper reports strong results in 2016 to 2023 and the abstract notes best performance with a 5-minute range; a QQQ summary shows 33.2% CAGR vs 14.9% for buy-and-hold with zero slippage assumed [S: https://www.cxoadvisory.com/technical-trading/day-trading-with-an-opening-range-breakout-strategy ]. Critiques: an independent replication on five index CFDs reproduced gross returns but found net zero after costs [S: https://www.mql5.com/en/blogs/post/776235 ], and another article says the result depends on a few extreme days [S: https://www.quantinsti.com/articles/opening-range-breakout-strategy/ ]. Honest expectation: possible small edge on high-relative-volume names, very sensitive to slippage; with the free IEX feed the opening range high/low will be slightly off the true consolidated range.
2. **VWAP strategies**: (a) trend: hold longs while price stays above VWAP and 9-EMA on rising relative volume; (b) reversion: fade extended moves of more than about 2 standard deviations from VWAP back toward VWAP in range-bound names, with a hard stop. Evidence is mostly practitioner, not peer-reviewed [U]. Test both as lanes; VWAP computed from IEX-only volume is distorted [U].
3. **Gap-and-go / gap-fade**: buy a pre-market gapper with a catalyst that breaks the pre-market high on high volume, with a stop under VWAP or the opening range. Practitioner evidence only [U]; the highest-variance setup because of halts and spreads.
4. **Momentum with relative volume**: enter on a break of the day's high with relative volume of 2 or more and price above VWAP; exit on a trailing stop (for example 1 ATR(5-minute)) or time stop. Mostly practitioner evidence [U].
5. **Intraday momentum on SPY (last half-hour)**: Gao, Han, Li, Zhou, "Market Intraday Momentum", Journal of Financial Economics 129(2), 2018, pp. 394 to 414 [V: https://econpapers.repec.org/RePEc:eee:jfinec:v:129:y:2018:i:2:p:394-414]. The return from the prior close to 10:00 (first half-hour) predicts the 15:30 to 16:00 return of the S&P 500 ETF in 1993 to 2013 data; predictive R-squared about 1.6% in sample, 1.2% out of sample, stronger with high volatility and volume [S: summaries]. Signal: if the first half-hour return is positive, buy near 15:30 and exit at the close; the reverse for negative (long-only version: skip negatives). Effect size is small, post-2013 persistence not verified here [U]; 1 trade/day on SPY, cheap to test.
6. **Mean reversion RSI(2) (daily)**: Connors-style: buy a liquid ETF or stock above its 200-day average after RSI(2) falls below about 10, sell when it closes above the 5-day average. Practitioner-published edge on indices, weaker in recent years [U]. It is a multi-day holding (overnight risk), so run it as a separate lane that is not "day trading" and does not interact with intraday margin.
7. **News momentum**: trade a fresh catalyst headline only with volume confirmation (section 3). Edge is mostly in the first seconds to minutes and is probably gone by the time a free feed and a retail order arrive [U]; run it in paper only and measure.

### Costs and realism the paper executor must model
- $0 commission, plus SEC Section 31 and TAF on sells (section 2).
- Slippage: for liquid large caps assume half the quoted spread plus a small impact on every market order; use limit-at-ask-plus-a-tick for entries or model the walk through the quote. For ORB/breakout entries use the next trade after the trigger, not the trigger price. The MQL5 replication result shows costs can erase the edge, so the default slippage should be pessimistic (for example 1 to 3 basis points on SPY/QQQ, 5 to 15 on mid caps) [thresholds U; tune from real paper fills at Alpaca].
- Use Alpaca's own paper account as a second check: its paper engine simulates fills from live quotes [V: Alpaca paper docs], but note it does not model queue position or market impact, and does not charge SEC/TAF the way live does [U].
- Dividends and splits: ignore for intraday; the engine must flatten before the close.
- Always flatten by about 15:55 (no overnight) for the intraday lanes.

---

## 6. Indicators to preload

All computed locally in the engine from 1-minute and 5-minute bars (built from Alpaca trades/bars) plus daily history:

| Indicator | Notes |
|---|---|
| VWAP (session, anchored from 9:30) and VWAP bands (1 and 2 standard deviations) | Volume from IEX only on the free plan; flag this in the UI |
| EMA 9, 20, 50, 200 | 200 on the daily and on the 5-minute chart |
| RSI(14) and RSI(2) | RSI(2) for the daily mean-reversion lane |
| MACD(12,26,9) | |
| ATR(14) on daily and on 5-minute | For stops and position size |
| Bollinger Bands (20, 2) | |
| Relative volume (time-of-day adjusted) | Needs 10 to 20 days of same-time cumulative volume history |
| Opening range (5, 15, 30 minute) high/low | Core for ORB |
| Pre-market high/low, prior-day high/low/close, gap % | Pre-market bars from the 4:00 session; IEX covers extended hours poorly [U] |
| Day high/low, spread, volume per minute | |
| Level 2 / order book depth | Not available on Alpaca free stock data (only top-of-book quotes; depth is [U]). Do not promise Level 2. IBKR sells it; Alpaca's paid plan is still quote-based [U]. Treat it as out of scope |

Each indicator needs a unit test against a hand-computed reference series, as with the existing engine tests.

---

## 7. Proposed architecture

The repo already has `engine/src/` (Rust, with `live/` kept separate by `scripts/check-live-gate.sh`), `market_mode.rs`, `exec.rs`, `learning.rs`, `lab.rs`, `backtest.rs`, and a Tauri `app/` UI. I did not read these in detail; the integration points below need confirming against the code before work starts.

### 7.1 Market-agnostic core plus venues
- Introduce a `Venue` abstraction: `Solana(pump.fun)` and `Stocks(Alpaca)`. The engine core owns lanes, gates, risk limits, the learning journal, Strategy Lab and the paper ledger; a venue supplies: instrument universe, price/quote stream, order-fill model, fee model, trading calendar, and (live only) the order submitter.
- Two independent switches in the UI and in `config.json`: **Market** (Crypto | Stocks) and **Money** (Paper | Real). The two venues can run concurrently with separate ledgers, separate lane sets and separate daily-loss/exposure caps (they do not share a "loss budget").
- The existing paper-mode "override loss limits to collect as many trades as possible" behavior and the "test several strategies on the same trade" shadow-lane idea carry over: in stock paper mode a signal fans out to every enabled strategy lane with its own virtual position, and the Lab compares them.

### 7.2 Stock venue, Alpaca
- Data: REST `data.alpaca.markets` for bars/snapshots/calendar; WebSocket `stream.data.alpaca.markets` for trades/quotes/bars/news (IEX feed on Basic); trade-update stream from the trading host for live/paper order status.
- Trading: `paper-api.alpaca.markets` for paper, `api.alpaca.markets` for live; one client, base URL chosen by mode.
- Paper mode fills: two options, run both and compare: (a) the internal simulator using live quotes and the section 5 cost model, the primary one, consistent with the crypto paper executor; (b) optionally mirror orders into Alpaca's paper account to cross-check fills. Start with (a) only.
- Fee model: commission $0; Section 31 fee on sells (config `secFeePerMillion = 20.60`); TAF per share on sells with cap (config); slippage per section 5.
- Calendar/clock from Alpaca's clock endpoint. Engine refuses new entries outside regular hours, flattens before close, and treats stale quotes as halted.
- Rate-limit handling: respect 200 trading requests/min and the data limits [S]; watchlist capped at 30 streamed symbols on Basic; show the cap in the UI.

### 7.3 Live gate for stocks
- Extend `scripts/check-live-gate.sh` so order-submit code for stocks may exist only under `engine/src/live/` (add patterns for the Alpaca live order submit path, for example a POST to `/v2/orders` combined with the live host, and any reference to the live trading base URL outside `live/`).
- Stock live mode stays locked until the same condition as crypto: the user has reviewed 100 or more paper trades **in the stock venue** (do not count crypto trades toward stock unlock). Add: minimum paper profitability evidence like the existing bootstrap holdout test, an account-type check (margin vs cash), the user's explicit typed confirmation, a hard daily loss limit, a max position size (for example 5% of equity), and a kill switch.
- Intraday-margin guard replacing the old "PDT guard": read buying power and any margin-deficit/maintenance warnings from the Alpaca account endpoint before each live order; block orders that would create an intraday margin deficit; for cash accounts track settled cash to avoid good-faith violations. Do not use the deprecated `pattern_day_trader`/`daytrade_count` fields (removal scheduled 2026-07-06 per Alpaca [V]; probably gone by now).
- Live changes proposed by the learning loop wait for user approval, same as crypto.

### 7.4 Keys and secrets
- Store the Alpaca key id and secret in the OS keychain (macOS Keychain, Windows Credential Manager, Secret Service on Linux), through a Tauri-side Rust keyring crate; never in `config.json`, never in logs, never in the browser extension. Separate entries for paper keys and live keys; live keys are never read when the gate is locked. The UI shows only the last 4 characters.
- Same for the Finnhub key (optional) and the SEC User-Agent contact string (stored as a setting, not a secret).

### 7.5 Learning, lanes, Lab
- Reuse the journal, review cadence, bounded parameter changes and holdout test. The shipped promotion rule needs at least 20 holdout trades with a positive mean and a positive lower bootstrap bound [from SPEC]; stock lanes use the same rule with their own whitelisted parameters (relative-volume threshold, opening-range length, stop in ATR multiples, VWAP band width).
- Strategy Lab: for each signal, record what every strategy would have done and the realized outcome, then rank by net expectancy after costs with a confidence interval. Obsidian vault memory and Discord notifications carry over (user decisions in memory notes).
- Because the stock market is open about 6.5 hours a day, and an entry signal may occur only a few times, expect far fewer paper trades per day than pump.fun; the 100-trade review may take weeks. Use a larger watchlist for paper (REST polling of 1-minute bars for more names) if the 30-symbol WebSocket cap limits sample size.

### 7.6 UI
- Header toggles: Stocks | Crypto, Paper | Real (Real disabled with the reason until the gate opens).
- Screens: watchlist/scanner (gappers, relative volume), chart with preloaded indicators, news panel with scores, open positions/lanes, journal, Lab, live-gate checklist.
- Charts: use a lightweight open-source library inside the app (for example lightweight-charts by TradingView, Apache-2.0 [U: verify licence/attribution requirement]) instead of TradingView's licensed Advanced Charts.

### 7.7 Hosts to allow in the network allowlist (for the app, and for Claude cloud sessions that touch them)
- `paper-api.alpaca.markets` (paper trading REST and trade-update stream)
- `api.alpaca.markets` (live trading REST; allow only when live is unlocked)
- `data.alpaca.markets` (market data REST, news REST)
- `stream.data.alpaca.markets` (market data and news WebSocket; a separate sandbox stream host exists [U], not needed)
- `data.sec.gov` and `www.sec.gov` (EDGAR; 10 requests/second, descriptive User-Agent)
- `finnhub.io` and `ws.finnhub.io` (optional; second news source)
- Optional: `api.tradier.com`, `sandbox.tradier.com`, `stream.tradier.com` if a Tradier venue is added.
- Documentation hosts (only needed for further research, not at runtime): `docs.alpaca.markets`, `alpaca.markets`, `www.finra.org`, `www.federalregister.gov`, `developer.webull.com`. These were unreachable in this research session.

---

## 8. Step-by-step setup for the user (plain language)

Paper trading first. Real money stays locked until the app says the gate is open.

1. **Create an Alpaca account**: go to alpaca.markets, choose Sign Up, and make a free account with your email. For paper trading you only need the email signup; no money and no ID are needed to use paper [V: Alpaca says paper trading is free for all users]. Opening a live account later needs identity verification and a bank transfer [U: standard broker onboarding].
2. **Get paper keys**: sign in to the Alpaca dashboard, switch to the "Paper" account at the top of the page, find "API Keys", click Generate. Copy the **Key ID** and the **Secret** right away; the secret is shown only once [U for the exact button names, which may differ].
3. **Paste into the app** (this is the planned flow once the feature is built): open Claude Trader, set Market to "Stocks" and Money to "Paper", open Settings, then "Stock connection", paste the Key ID and the Secret into the two boxes, press Save. The app stores them in your computer's secure keychain, not in a file.
4. **Check the connection**: press "Test connection". The app shows your paper balance (Alpaca paper starts at a default virtual balance, $100,000 by default [U]; you can reset it in the dashboard) and whether the market is open.
5. **Optional news key**: create a free Finnhub account and paste its API key in Settings, News. Alpaca's own news works with the same Alpaca key and needs nothing extra.
6. **Optional EDGAR setting**: type your email into the "SEC contact" box so the app can identify itself to the SEC as the SEC requires.
7. **Run paper mode** for several weeks. The app collects trades across all strategy lanes and shows which are net-positive after costs. Leave it running during US market hours (9:30 to 16:00 Eastern; 6:30 to 13:00 Pacific).
8. **Going live (later, only if the paper results justify it)**: open and fund a live Alpaca account (choose a margin account if you want to day trade freely; with a cash account the app will limit you to settled cash). Generate live keys on the live side of the dashboard, paste them in "Live keys" (kept locked), review the 100 or more stock paper trades, pass the gate checklist, and type the confirmation phrase. Start with a very small amount you can afford to lose.
9. If anything looks wrong, use the kill switch in the app; the engine flattens positions and stops trading.

---

## Unverified items to check before building
- Exact Alpaca Basic limits (30 WebSocket symbols, 200 requests/min, 1 stream connection, historical news depth on Basic) and any plan changes in 2026: read https://docs.alpaca.markets/us/docs/about-market-data-api directly.
- FINRA Notice 26-10 text: $2,000 minimum, deficit satisfaction window, 90-day restriction, phase-in date (https://www.finra.org/rules-guidance/notices/26-10).
- Current TAF rate and whether the Oct to Dec 2026 pause was approved.
- Whether a dedicated EDGAR 8-K RSS URL is the best option versus the `data.sec.gov` submissions API.
- Alpaca paper balance default, paper fee modelling, extended-hours order rules.
- Webull sandbox and rate limits; Tradier current free-tier streaming terms; Robinhood agentic trading terms (not recommended either way).
- Post-2013 persistence of the SPY last-half-hour effect, and the current performance of ORB net of realistic costs. Both should be settled by the app's own paper data.

## 9. Focus on SPY and QQQ (index ETFs)

The stock paper mode now defaults to `stocks.focus` = SPY and QQQ, mode `focus` (config.json `stocks.focus`; modes `focus`, `focusPlus`, `wide`). Reasons and thresholds:

- **Cheapest fills.** SPY and QQQ are the most liquid US instruments; a one cent spread on a price near 500 is under 1 basis point, matching the 1 to 3 bp slippage assumption in section 5 [thresholds U].
- **Lane fit.** ORB, VWAP pullback and reversion, the daily RSI(2) lane and the last-half-hour lane all come from index-fund evidence or work on any liquid name (Zarattini et al. tested QQQ; Gao et al. tested SPY; the RSI(2) result is on index funds) [V, see section 5]. The Gao et al. paper tested SPY only; running it on QQQ is an extension with no paper of its own [U].
- **Gap and go.** Stock gapper levels (2% gap, relative volume 2) practically never occur on an index fund. Starting values on index terms: gap at least 0.4% and at least 0.35 times the daily ATR as percent of price (so a calm day needs a smaller gap and a wild day a bigger one), relative volume at least 1.2. SPY's daily ATR(14) is typically near 1% [U, check against the app's own daily bars]; these are unverified guesses to be tuned by paper results.
- **Stocks in play.** The ORB paper restricts to the top 20 relative-volume stocks; with a two symbol universe that ranking is meaningless, so an index fund counts as in play from relative volume 1.0 [U].
- **News momentum is skipped** for index funds: their headlines are market wide (Fed, CPI, jobs, mega cap earnings), the move is in the whole market within seconds, and there is no single ticker headline to follow [S: consistent with the section 3 point that a free feed arrives after the move].
- **Several lanes on one symbol** are allowed so lanes are compared on the same trade. Total exposure per symbol is capped at 50% of the account (`maxSymbolPct`) and by buying power.
- **focusPlus** sizes non-focus names at 0.5 times (`otherSizeMult`) while they are still watched and traded; **wide** keeps the earlier 20 core names plus gappers.

## 10. Pattern memory and Time Travel (paper only)

Two background features for the stock paper mode. Neither places an order anywhere; both read history from the broker's free data.

**Pattern memory.** After hours the app loads years of one minute bars for the focus symbols (default SPY and QQQ) and daily bars for context: the eleven sector funds, IWM, DIA, eight large companies and VIXY as a fear gauge proxy (the real VIX index is not available on the free plan; VIXY is a fund that holds VIX futures and loses value over time, so only its change and a z score of its log price are used). It tries the all exchange feed (older than 15 minutes is allowed on the free plan [U, not tested here]) and falls back to the one exchange feed; the feed is recorded per stored day. Each 5 minute slot of each day becomes a scenario: 17 numbers (moves over 5, 15 and 60 minutes and since the open, distance from VWAP in daily ATR units, position in the opening range, relative volume by time of day, gap, time of day, day of week, yesterday's range and move, share of sector funds up yesterday, fear gauge change and level, event day flag, news score) and six outcomes (+15, +30, +60 minutes, to the close, best and worst excursion). The news score is always 0 in history (no historical news is loaded) and has weight 0 in the match. Numbers are quantised to 16 bit integers with fixed steps and stored compressed, one blob per symbol and day, in `pattern-memory.sqlite` beside the main database (so it moves with the data folder; the retention setting deletes older days).

The matcher is a nearest neighbour search: the numbers are normalised with the mean and spread of the allowed past days only, one best match per past day is kept, the 50 closest are weighted by closeness and by age (half life two years), and the answer is the expected move at four horizons, the share of matched days where a long beat its cost after 30 minutes, an effective sample size and the five most similar dates. Regime numbers (breadth, fear gauge, event day) count more in the distance. A question asked for day D can only see days before D minus a 3 day purge gap; the normalisation is fitted on those days too.

The **vote** is boost (size times 1.25), neutral, reduce (times 0.5) or skip, from fixed thresholds written in code before any data was looked at (win share at least 60% and expected move at least twice the cost for boost; at most 40% and a negative expectation for skip; fewer than 15 effective days is always neutral). Every stock trade records the vote it would have received. The vote changes paper trades only when the weekly **check** passes. Its test set is the replayed lane trades, net of costs, each with the vote it was given by a memory holding only earlier days; in replay lanes do not share money or symbol room, and a day replayed twice counts once. A trade's gain is (vote size minus 1) times how much it beat its lane's average on earlier days. Gains become one number per day, weighted back to how common that kind of day is. It needs 60 such days, a mean above 0 with a lower 95% block bootstrap bound (blocks of 5 days) above 0, kept trades that made money after costs, each time ordered third at least break even, no loss on the days after it was first switched on, and no contradiction from real paper trades once there are 30. Otherwise it is **shadow only**, and the dashboard says so.

**Time Travel.** When the US market is closed (not within 30 minutes of the open or 10 minutes after the close), Stocks is on, the kill switch is off, no live position is open and the laptop is plugged in (setting), a low priority thread replays one stored day at a time at up to 60 times real speed (setting, 1 to 600). A day runs in its own engine instance with no database, the same lanes, paper executor, fees and fill rules, with four prices per minute (open, the nearer extreme, the other extreme, close) so stops and targets see the high and low. A bar's signal reaches the lanes when the next minute opens, so an entry pays that open. The lanes see only bars up to the current minute; the daily history, the volume profile and the pattern matcher all use data before that day. Two yardsticks are computed from the stored bars and shown with the stock strategies, live days and replayed days apart: random entries with the opening range stop, and buy at 9:30 and sell before the close, both after the same costs. Replay trades go to a separate table, are tagged by kind of day, and are left out of the real paper balance, the top bar and the 100 trade review. Days are picked at random with weights that favour kinds of day (Fed days, crashes, selloffs, rallies, gaps, event days, choppy, calm) that were rarely seen or that the lanes lose on.

**Economic calendar.** `engine/src/stocks/econ.rs` holds FOMC decision days 2016 to 2027, CPI days (exact for 2023 and 2024, a second Wednesday rule for the other years) and jobs report days (first Friday rule), written from memory with no network. Every row is marked unverified. Check against federalreserve.gov/monetarypolicy/fomccalendars.htm and bls.gov/schedule/news_release/. A wrong flag is noise, not lookahead.

**Honest caveats.** Pattern matching on price history often finds noise; with 17 numbers and a few thousand days, similar looking days are frequently just coincidence. The check exists because the likely answer is "no edge". Replay results are optimistic where the fill model is: bars are one minute and the quote spread is synthetic, so replay P/L is for comparing lanes and kinds of day, not a forecast. The first third of the history is only ever memory. The event table, the free plan's access to older all exchange bars, the endpoint paging for years of one minute data and the feed's volume mismatch between history (all exchanges) and the live stream (one exchange, handled by using the live relative volume the lanes already measure) are all unverified until a real run.

**Cost.** Disk: about 5 KB of compressed bars and about 2.5 KB of scenarios per symbol and day, so about 40 MB for ten years of SPY and QQQ and up to 150 MB with poorly compressing data. Memory: 52 bytes per scenario, about 190,000 scenarios per symbol for ten years, so about 10 MB per symbol; capped at 600,000 scenarios per symbol (about 31 MB). Network: about 130 requests per symbol for ten years of minute bars, spaced under the 150 per minute client limit. These are estimates from fake data, not measured on real bars.


---

## Extended hours (pre-market and after hours), paper only

Added 2026-12-18. Nothing here was fetched from a primary source in this session; every item is tagged as in the sections above.

- Sessions [U for exact venue hours, general knowledge]: pre-market 4:00 to 9:30 am New York, after hours 4:00 to 8:00 pm, and on early close days (1:00 pm close) after hours runs 1:00 to 5:00 pm. 1:00 to 5:00 pm Pacific on a normal day is 4:00 to 8:00 pm New York.
- Order rules [S, from memory of Alpaca's docs, recheck before any real order is ever built]: extended hours orders must be limit orders with the extended hours flag and a day time in force. The paper executor copies this: limit only, filled only when marketable against a fresh quote.
- Data [U]: the free IEX feed trades only part of the extended day (roughly 8:00 am to 9:30 am and 4:00 pm to 5:00 pm New York as far as I remember), so quotes after 5:00 pm are often missing or stale. A quote older than 30 seconds means no trade. The app keeps the data connection open from 3:55 am to 8:00 pm on trading days only.
- Costs: the paper model uses 2.5 times the regular slippage, half the participation of the quoted size, a limit buffer of 8 basis points and a spread cap of 0.05 percent (5 basis points). These numbers are guesses, not measured.
- Lanes that run: VWAP reversion and relative volume momentum (on extended session bars, VWAP anchored at the session start), after hours earnings drift, pre-market gap continuation. Evidence for the two new ones is weak and unverified: post earnings drift (Bernard and Thomas 1989, from memory [U]) is about single stocks over days; overnight return research (Lou, Polk, Skouras 2019, from memory [U]) does not test a pre-market rule. Opening range, gap and go, VWAP pullback, the last half hour lane, news momentum and the daily swing lane skip with a written reason.
- Risk rules: regular session day positions still flatten before 4:00 pm (setting: hold into after hours, default off). After hours positions flatten by 7:55 pm (4:55 pm after an early close). Pre-market positions flatten by 9:25 am, or become regular positions if the setting allows. Nothing is held overnight except the daily RSI(2) swing lane.
- Time Travel runs only while the market is fully closed (8:00 pm to 4:00 am New York, weekends, holidays) when extended hours trading is on.
