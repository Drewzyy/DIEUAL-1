# SPY/QQQ intraday: what would most improve paper results and learning

Written 2026-12-23. Read with docs/stocks-research.md (brokers, rules, costs, indicators), which this does not repeat.

## How much to trust this

- **[code]** read in this repository's source, or arithmetic on it. Not run.
- **[snippet]** seen only in web search results. No paper or web page was opened: the hosts tried were blocked by this session's network settings. Treat every such number as a lead to check, not a fact.
- **[memory]** from the writer's general knowledge, not checked.
- To verify the sources later, allow papers.ssrn.com, alexandria.unisg.ch, docs.alpaca.markets, www.federalreserve.gov and www.bls.gov.

Short version: the biggest gains come from fixing how trades are sized and measured, not from adding strategies. No source found shows an intraday edge on SPY/QQQ that is clearly larger than this engine's round trip cost (about 5 basis points: 2 bps slippage per side, spread, cent rounding, fees) [code].

Constraints that apply to every item: long only, one entry per lane per symbol per day, intraday positions flatten 5 minutes before the close. Published results that are long and short, leveraged, or held to the 16:00 close will not transfer in full.

## Ranked improvements (impact over effort)

### 1. BUG: whole share rounding disables parts of the engine

- **What [code], at default settings:** `ledger::size_shares` floors to whole shares. Defaults are $10,000 cash and `size_pct` 10, so one position is about $1,000. SPY was about $730 on 2026-12-21 and QQQ about $650 on 2026-12-07 [snippet].
  - Regular session entries are exactly 1 share.
  - Extended hours use half size (about $500), which floors to 0, so `ext_buy_fill` returns nothing. **The pre-market and after hours lanes cannot trade SPY or QQQ at all.** The tests pass because they use prices near $100.
  - Once the pattern vote is active (it is shadow until the gate passes), "reduce" (0.5x) floors 1 share to 0, so it acts as "skip". "Boost" (1.25x) floors back to 1, so it does nothing.
  - If equity drops below about 10 times the share price, the regular lanes stop trading that symbol too.
  - The 10% size cap always binds before `risk_pct` 0.5, so risk based sizing never has any effect.
- **Why it matters:** missing trades and a vote that cannot be measured. Every learning number built on size is distorted.
- **How:** allow fractional shares (round down to 0.001) in `ledger.rs` (`size_shares`, `buy_fill`, `sell_fill`), `extended.rs` (`ext_buy_fill`, `ext_sell_fill`) and the `want < 1.0` check in `core.rs` `open`. Fees already round up per trade, so add a minimum order value (for example $50). Add a test at a $700 price. Stopgap with no code: reset the paper account to $100,000, but `Core::reset` deletes all stock trades, so export first.
- **Source:** code; Alpaca supports fractional shares, including extended hours limit orders [snippet] https://docs.alpaca.markets/docs/fractional-trading . Check that SPY and QQQ are marked fractionable in the Assets API.
- **Impact:** high. **Effort:** small.

### 2. MEASUREMENT: make the walk forward gate test what actually trades

- **What [code], `validate.rs`:**
  - The gate scores the vote on hourly unconditional 30 minute longs, not on any lane's entries.
  - `COST_PCT` is in both `base` and `mu`, so it cancels: the gate does not test whether anything beats costs.
  - `COST_PCT` is 3 bps, under the ledger's roughly 5 bps (it still affects `vote_of`).
  - The bootstrap (`stats::bootstrap_mean_ci`) resamples days independently, so clustered regimes make the range too narrow.
  - It reruns every week on nearly the same days. Repeated looks will sooner or later pass by luck.
  - Lanes themselves have no gate, and 11 lanes times several exit twins is already dozens of trials.
- **Also [code]:** `symbol_room` holds all lanes to 50% of equity in one symbol and each takes about 10%. After about 5 open SPY positions, later lanes are blocked in `LANES` list order, so lane results depend on that order. Score every lane at a fixed notional in a shadow ledger outside cash and the symbol cap.
- **How:** (a) add a per lane scorecard in net and gross bps per trade, live and replay kept apart; (b) gate on lane entries with and without the vote; (c) use a block bootstrap (blocks of about 5 to 10 days) in `stats.rs`; (d) require the verdict to hold on days after it first turned active; (e) count trials and apply a multiple testing correction (deflated Sharpe, or Hansen's SPA test) before calling any lane good; (f) set `COST_PCT` from `SlipModel`.
- **Source [snippet]:** Deflated Sharpe https://papers.ssrn.com/abstract=2460551 ; Probability of Backtest Overfitting https://papers.ssrn.com/abstract=2326253 ; SPA test https://bashtage.github.io/arch/doc/multiple-comparison/generated/arch.bootstrap.SPA.html
- **Impact:** high (stops the app from learning noise). **Effort:** medium.

### 3. BUG: the event calendar is wrong

- **What:** `econ.rs` marks all rows unverified. Checked against search results:
  - FOMC 2027 was revised on 2026-11-12: October 26-27 is a strategy session with no rate decision, and the December 7-8 meeting moved to November 16-17 [snippet] https://www.federalreserve.gov/newsevents/pressreleases/monetary20261112a.htm . So (10,27) should go and (12,8) should be (11,17).
  - CPI 2026 actual days: Jan 13, Feb 13, Mar 11, Apr 10, May 12, Jun 10, Jul 14, Aug 12, Sep 11, Oct 14, Nov 10, Dec 10 [snippet, third party lists] https://www.usinflationcalculator.com/inflation/consumer-price-index-release-schedule/ . The second Wednesday rule gets only 4 of 12 right.
  - Jobs 2026 actual days: Jan 9, Feb 11, Mar 6, Apr 3, May 8, Jun 5, Jul 2, Aug 7, Sep 4, Oct 2, Nov 6, Dec 4 [snippet] https://www.bls.gov/schedule/news_release/empsit.htm . The first Friday rule misses January, February, May and July.
  - 2027: the first jobs report is Jan 8, not Jan 1 [snippet]. CPI Jan 13, Feb 11, Mar 10, Apr 13, May 12, Jun 10 [snippet, third party]; later months disagree between sources.
- **How:** put real dates in `econ.rs` for 2016 to 2027 (2025 was also disrupted by the shutdown and was not checked here). Then delete the stored scenarios so `history::build_scenarios` rebuilds them: it skips days it already has.
- **Impact:** medium (the event flag feeds the pattern memory and day labels). **Effort:** small.

### 4. MEASUREMENT: honest replay and cost numbers

- **What [code]:**
  - `replay.rs` fills an entry at the close of the bar that made the signal. Live, the order comes after the bar arrives.
  - Replay feeds regular session minutes only, so extended lanes never replay and gap and go falls back from the pre-market high to the 5 minute range.
  - `regime_of` uses that day's high, low and close. It is a hindsight label: fine for reporting, never usable as an entry filter.
  - `pick_day` favours weak and rare regimes, so raw replay averages are not representative.
- **How:** fill replay entries at the next minute's open; weight replay results back by regime frequency in any summary; show replay and live apart (`synth_quote` adds a 2 bps spread on top of slippage, so replay costs about 6 bps round trip against roughly 4.5 to 5 live); store the quoted spread at entry and exit, and report each lane at 0.5, 2 and 4 bps slippage. Do not lower the 2 bps default until Alpaca paper fills show what is real.
- **Source:** code.
- **Impact:** medium to high. **Effort:** small to medium.

### 5. MEASUREMENT: add a control lane and a benchmark

- **What:** a lane that buys SPY/QQQ at a random or fixed minute with the same stop, size and exits, plus the plain 9:30 to 15:55 return for each day. A lane is interesting only if it beats both after costs.
- **Why:** long only lanes can look good just because the market rose. Long run studies find most of SPY's gain came overnight, not intraday [snippet] https://github.com/NafizNoor1/overnight-anomaly (unreviewed; an ES futures source found the opposite).
- **How:** one entry in `lanes.rs` `LANES` with a seeded minute per day (`Snap` has no date today, so add it for the seed). Run it, and any new lane, as a shadow position outside cash and the symbol cap, or it will crowd out other lanes; excess over control in the scorecard from item 2.
- **Impact:** medium to high for learning. **Effort:** small.

### 6. EDGE to measure: "noise area" intraday momentum (one new lane, shadow only; do item 4 first)

- **What:** Zarattini, Aziz, Barbon, "Beat the Market". The band is the usual absolute move from the open at that time of day over the last 14 days. Outside the band is treated as trend. Checks every 30 minutes; a long exits when price falls below the higher of the upper band and VWAP, else at the close [snippet, plus memory for the check times]. Before coding, read the paper for the gap adjustment to the band.
- **Evidence:** paper reports 19.6% a year, Sharpe 1.33, 2007 to early 2024, net of costs, long and short with volatility sizing [snippet] https://concretumgroup.com/beat-the-market-an-effective-intraday-momentum-strategy-for-sp500-etf-spy/ . An independent replication reports Sharpe 1.34 in sample but 0.39 out of sample (May 2024 to March 2026, 9.4% total against 29.5% buy and hold) [snippet] https://papers.ssrn.com/sol3/papers.cfm?abstract_id=7290621 . A second replication also reports an edge that survives small slippage, weaker when the variant is reselected [snippet] https://github.com/giovannibrusco/zarattini-2024-momentum-spy .
- **Cost warning:** the replications cited assume about $0.001 to $0.005 per share of slippage [snippet]. This engine charges 2 bps, about 15 cents per side on SPY at $730, the same standard used below to reject ORB. The strategy's profit per trade in bps was not found, so it may not clear this engine's cost. The 2 bps default largely decides the verdict on every lane, so calibrate it (item 4) first.
- **How:** band table from minute history in `indicators.rs` (`core` live data: extend `runtime::load_profiles`, which fetches 16 calendar days, to at least 25); a `noise-area` lane in `lanes.rs`; move the position stop at each half hour in `core.rs`. Long only drops the short half of the published result.
- **Why still worth it:** best documented candidate on exactly this symbol, rules are simple and fixed, few free parameters.
- **Impact:** unknown, could be zero. **Effort:** medium.

### 7. EDGE to measure: better last half hour lane

- **What:** `spy-last-half` uses only the first half hour return (Gao, Han, Li, Zhou 2018, 1993 to 2013, out of sample R squared about 1.2%, stronger on volatile and news days) [snippet] https://econpapers.repec.org/RePEc:eee:jfinec:v:129:y:2018:i:2:p:394-414 . Baltussen, Da, Lammers, Martens (2021) find the return from the previous close to 15:30 predicts the last 30 minutes across 60+ futures, linked to option and leveraged ETF hedging, data to 2020 [snippet] https://pure.eur.nl/en/publications/hedging-demand-and-market-intraday-momentum/ .
- **Caution:** one practitioner post finds the effect flat in every year since 2022 [snippet, weak] https://dev.to/firmtape/intraday-momentum-is-dead-in-the-0dte-era-we-measured-it-on-1085-spx-sessions-43g0 . A summary puts the effect at about 4 bps after a 1% morning [snippet], below this engine's cost.
- **How:** `twins` cannot do this: they copy an entry that already happened and change only the exit, and the lane enters only when the first half hour is positive. Instead log both predictors and the last half hour return for every day (an offline pass over stored minute bars, then live), or add separate shadow entries. Let this lane exit 1 minute before the close instead of 5 (`ledger.rs` `check_exit_with` already takes an override).
- **Impact:** low, measure only. **Effort:** small.

### 8. LEARNING: record what was known at entry

- **What:** add to the trade `features` JSON: prior day range, daily ATR percentile, fear gauge (VIXY) z score, gap, event flags, minutes since open, noise band position. Look for patterns only after a few hundred trades, and count each look as a trial.
- **Why:** intraday momentum is reported stronger on volatile days [snippet, Gao et al.]. Filtering now would just cut the sample.
- **How:** `core.rs` `open` and `open_ext`; reuse `features::context_for`.
- **Impact:** medium later. **Effort:** small.

### 9. DATA: check how far the free IEX feed drifts from the full market

- **What:** live lanes use IEX (a few percent of US volume; IEX reports about 4% including off exchange [snippet] https://www.marketsmedia.com/iex-is-fastest-growing-equities-exchange/ ). The free plan can read full market (SIP) history older than 15 minutes [snippet] https://docs.alpaca.markets/us/docs/market-data-faq .
- **How:** a nightly job in `history.rs` that compares the day's IEX and SIP opening range, VWAP, day high and signal times, and stores the differences. Pattern memory history prefers SIP (falling back to IEX) while live is IEX [code]; its volume ratios are like for like, but VWAP distance and range features can differ.
- **Impact:** medium (tells you which signals to distrust). **Effort:** medium.

### 10. BUG, small: dividends lower the measured gap

- **What [code]:** bars are requested with `adjustment=split`. On SPY ex dividend days the open sits lower by the dividend (roughly 0.25% [memory]), against a 0.4% gap threshold. The gap reads too low, so the long only gap lane misses trades; it does not take false ones.
- **How:** keep `split` adjustment and subtract the dividend from the previous close on ex dividend days only (a small dated table). Do not switch the daily bars to `adjustment=all`: replay and scenario building compare the daily previous close with split adjusted minute opens, so back adjusted dailies would create large false gaps in old days.
- **Impact:** low. **Effort:** small.

## Order of work

1, 3 and 5 are small and safe. Then 4 and 2. Only then 6 and 7, so they are judged with calibrated costs and the better scorecard.

## Reference repos (read only; do not run or copy code)

Nothing was cloned or run. Stars and last push dates could not be checked, and licenses are from search results unless marked [memory]. Check the LICENSE file before reusing even an idea's code.

| Repo | Use | License | Trust note |
|---|---|---|---|
| https://github.com/alpacahq/alpaca-py | API behaviour, feeds, bar fields | Apache-2.0 | Official broker SDK |
| https://github.com/alpacahq/cli | API usage examples | Apache-2.0 | Official |
| https://github.com/alpacahq/alpaca-mcp-server | API coverage | MIT | Official, but it can place orders: do not connect it to this project |
| https://github.com/giovannibrusco/zarattini-2024-momentum-spy | Item 6 rules, anti overfitting protocol | not seen | Individual, unreviewed. A pull request notes reports predate a bug fix |
| https://github.com/PazSheimy/spy-intraday-momentum-oos | Item 6 out of sample test | not seen | Individual, paired with an SSRN preprint |
| https://github.com/giovannibrusco/zarattini-2023-orb-qqq | ORB cost stress test | not seen | Individual, unreviewed |
| https://github.com/QuantConnect/Lean | Fill and slippage modelling | Apache-2.0 | Large established project |
| https://github.com/nautechsystems/nautilus_trader | Rust backtest and live parity design | LGPL-3.0 | Active; owner name [memory] |
| https://github.com/stefan-jansen/zipline-reloaded | Event driven backtest design | Apache-2.0 | Community fork; owner name [memory] |
| https://github.com/polakowo/vectorbt | Parameter sweep ideas | Apache-2.0 with Commons Clause (not open source) | Owner name [memory] |
| https://github.com/mementum/backtrader | Order and fill semantics | GPL-3.0 | Unmaintained; owner name [memory] |
| https://github.com/skfolio/skfolio | Combinatorial purged cross validation | BSD-3-Clause | Established library |
| https://github.com/bashtage/arch | SPA and block bootstrap | not seen | Widely used; owner name [memory] |
| https://github.com/esvhd/pypbo | Overfitting probability, deflated Sharpe | unclear (a mirror says AGPL-3.0) | Small, likely old |
| https://github.com/d-e-s-o/apca | Rust Alpaca client, for comparison | GPL-3.0: copy nothing | Individual, long standing |
| https://github.com/rsheftel/pandas_market_calendars | Cross check holidays and early closes | MIT | Maintained |

## Rejected (and why)

| Idea | Reason |
|---|---|
| Opening range breakout as a bet to scale up | A QQQ replication breaks even at about 2.2 cents per share of slippage [snippet]; this engine charges about 13 cents per side on QQQ (2 bps). A five index replication found net zero [snippet] https://kruegeralgorithms.com/en/research/opening-range-breakout-paper-replication . Keep the lanes as measurements, no new variants |
| VWAP trend as a new lane (Zarattini, Aziz) | QQQ 2018 to 2023, long and short, very high turnover, commissions stated but no slippage detail seen [snippet] |
| Gap fill fade | Only blog statistics; small gaps fill often mostly because the daily range is much larger [snippet] |
| Overnight holding | Outside an intraday, flatten before close design; results conflict by instrument [snippet] |
| Pre-FOMC drift lane | Weakened or gone after 2015 [snippet] https://pmc.ncbi.nlm.nih.gov/articles/PMC7525326/ . Keep the event tag |
| CPI day lane | No research on recent CPI day intraday behaviour found |
| 0DTE or dealer gamma signals | Needs dealer positioning that is inferred, not observed, and option data this app does not have; findings conflict [snippet] https://quantpedia.com/do-sp500-0dtes-options-increase-market-volatility/ |
| Volatility targeted or leveraged sizing now | Out of sample benefit is disputed (Cederburg et al. 2020 against DeMiguel et al. 2024) [snippet]; leverage is outside this app |
| Paid SIP feed | Do item 9 first |
| More lanes beyond item 6 and the control | Each adds trials and makes luck look like skill |
