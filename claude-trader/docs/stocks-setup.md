# Stocks: setup in plain steps (paper only)

This version trades US stocks and ETFs with pretend money only. It reads prices and news from Alpaca's free data. It never sends an order to any broker. Real money for stocks is locked and not built yet.

Crypto keeps working as before, and both can run at the same time with separate pretend balances.

## What you need

1. A computer that is on and awake during US market hours: 9:30 to 16:00 New York time (6:30 to 13:00 Pacific, 9:30 to 16:00 Eastern). The app connects about half an hour before the open and disconnects after the close.
2. A free Alpaca account (only an email is needed for paper trading).
3. Optional: a free Finnhub key and your email address for company filings.

## Steps

1. Go to alpaca.markets and press Sign Up. Make a free account with your email.
2. After signing in, switch to the Paper account (the switch is near the top of the dashboard). Find API Keys and press Generate. Copy the Key ID and the Secret at once. The Secret is shown only once. Paper Key IDs start with PK. The app refuses a Key ID that starts with AK (a real money key).
3. Open Claude Trader, then Settings, then Connections, then Stocks. Paste the Key ID and the Secret and press Save. They go into your computer's secure storage (Windows Credential Manager or the Mac Keychain). They are never written to a file in plain text, never logged, and the page only ever sees the last four characters.
4. Press Test connection. You should see your paper balance and whether the market is open.
5. Optional news key: make a free account at finnhub.io, copy the API key, paste it under Finnhub key, Save, then Test.
6. Optional filings: type your email under SEC contact email and Save. The SEC asks every program to say who is calling. The email goes only into that request.
7. On the Dashboard, in the Markets box, switch Stocks on. Leave Crypto on or off as you like.
8. Leave the app running during market hours. Watch the Stocks widgets: positions, strategies, watchlist and news.
9. After you have looked through the stock trades, press I reviewed my trades. Real money for stocks stays locked until 100 stock paper trades are reviewed, and it is also not built yet, so the lock stays.
10. If anything looks wrong, use the red Kill switch. It closes every open stock position (paper) and stops new stock trades, together with crypto.

## How it works

- Universe: 20 busy ETFs and large companies (SPY, QQQ, IWM, DIA, XLF, XLK, XLE, SMH, AAPL, MSFT, NVDA, AMZN, META, GOOGL, TSLA, AMD, AVGO, NFLX, JPM, BAC) plus up to 10 gappers. A gapper is a stock above 5 dollars, under 500, with at least 20 million dollars of average daily trading, a spread under 0.1 percent, a daily range of at least 1 percent, a gap up of at least 2 percent and (when the app can tell) relative volume of at least 1.5. The stream is capped at 30 symbols by the free plan.
- Lanes (all long only, regular hours only, flat before the close): opening range breakout 5 and 15 minutes, VWAP trend pullback, VWAP mean reversion, gap and go, relative volume momentum, SPY last half hour, news momentum, and a daily RSI(2) swing lane that holds for days. Each lane looks at the same snapshot of the same symbol, so one setup can be taken by several lanes, and the Strategies card compares them. The evidence text on each lane says how strong the research is. Most of it is weak.
- Exit comparison: for every intraday entry the app also follows the same entry with other exits (stop and 2R target, hold to the close, 30 minute limit, 2 ATR trail) and shows the average result.
- Fills are pretend: you pay the ask plus a pessimistic slippage (2 to 3 basis points for large names, 10 for the rest), sells get the bid minus slippage and pay the SEC fee (20.60 dollars per million sold) and the FINRA activity fee. Commission is zero. A quote that stops updating for 15 seconds is treated as a halt: nothing sells at a made up price, and the exit fills at the first fresh price.
- The old pattern day trader rule is gone (replaced in 2026 by margin checks at the broker), so the app does not count day trades. A Cash account type delays sale proceeds one trading day (T+1).
- Paper mode takes every trade it can: no daily loss stop (switch in Settings, Stocks). With the switch off, new stock trades stop for the day after a loss of 3 percent.
- News: Alpaca's Benzinga feed is read every minute. Each headline gets a score from a fixed keyword list that fades over 30 minutes. A headline alone never triggers a trade. The app records what the price did 5, 15 and 60 minutes later.

## Addresses the engine contacts (allow these if a firewall asks)

| Address | Used for |
|---|---|
| paper-api.alpaca.markets | read the paper account and the trading calendar (no orders are sent) |
| data.alpaca.markets | prices, history, snapshots, news |
| stream.data.alpaca.markets | live prices over a web socket (and the optional news stream) |
| data.sec.gov | company filings |
| www.sec.gov | the ticker list and filing pages |
| finnhub.io | optional company news |
| ws.finnhub.io | not used in this version |

None of these were reachable from the build computer, so the clients were tested from recorded sample answers only.

## Limits to know

- The free plan streams one exchange (IEX): volume, VWAP and relative volume are rough, and small stocks can go quiet.
- The free plan allows 30 streamed symbols, one stream connection and about 200 requests a minute (the app stays at 150).
- Day trading loses money for most people. Nothing here is financial advice.
