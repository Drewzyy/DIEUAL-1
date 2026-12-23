# pump.fun edge research (paper trading)

Written 2026-12-23. Research only, no code changed. Scope: what would most improve paper results and speed of learning for pump.fun coins.

## Read this first

- No source found shows a pump.fun entry rule with positive net return that survives an honest out-of-sample test. SPEC 13c still stands: the core scalp may lose money. The most valuable work is making the paper result trustworthy and learning faster from it.
- Win rate alone is a bad target. A small take-profit raises win rate and can lose more money. Judge every change by average net return per trade after all costs, with a range, and show win rate beside it.
- About 22 lanes are already compared. With that many, some will look good by luck. Do not add lanes before items 1 to 3 are done.

How strong each source is: "code" = read in this repo; "official" = read in pump.fun or PumpPortal documentation; "own analysis" = my own quick count on a public dataset whose quality I cannot vouch for; "snippet" = only a web search summary was seen (arxiv.org, bitquery.io, huggingface.co, kaggle.com and dune.com are blocked in this session, so no paper below was read).

## Ranked improvements

Tags: FIX (wrong today), NEW, EXTEND, TUNE.

### 1. Make paper fills honest (FIX, effort small to medium)

Three separate problems, found by reading the code. Test each with a unit test, then rerun the Lab on stored recordings and compare.

a. Sells are optimistic in a crash. `engine/src/paper.rs` `sell` measures slippage as `gross` against `curve.price()` of the curve read AFTER the delay. That is only our own price impact, so a 30% drop during the 400 to 1200 ms delay never trips the 15% cap. `buy` does compare with the quoted price. A live sell carries a minimum output set at decision time and would revert, pay fees and retry. How: pass the decision price into `Executor::sell` (`exec.rs`, `paper.rs`, caller `trader.rs` `sell_piece`), compare the fill with it, and refill the quote on each retry. The replays differ: `backtest.rs` does delay the sell but has no slippage cap, and `twins.rs` sells at once with no delay, cap or failure, so twin results are more optimistic still. Expected: paper stop-loss results get worse, and closer to live.

b. Sells are pessimistic because our own buy is missing from the curve. A paper buy never changes the observed reserves (`trader.rs` `current_curve` returns chain data only), so the sell walks a curve that does not hold our SOL. On a flat market the round trip then returns about size times (1 - 2 x size / virtual SOL). A real round trip on a flat curve would return the full size before fees, so at 30 virtual SOL paper loses about 0.7% too much at 0.1 SOL and 1.7% too much at 0.25 SOL. It also makes `exits.rs` see every position slightly under water from the start, so stops fire a little early. How: before quoting a sell, move the observed curve to where it would be with our remaining tokens bought: v_tokens2 = v_tokens - tokens_remaining, v_sol2 = v_sol x v_tokens / v_tokens2, then sell into (v_sol2, v_tokens2). This also handles partial sells. It assumes other traders would have traded the same token amounts without us. One helper in `curve.rs`, used by `paper.rs`, the price passed to `exits::evaluate`, `twins.rs` (`sell` and its price) and `backtest.rs` (`run_position_core`), which all sell into the observed curve today. Expected: all lanes improve by roughly this amount, with no change in real edge.

c. Latency. Run every Lab comparison at more delays than 1000 and 2500 ms (`config.json` `lab.delaysMs`, add 400 and 5000). A rule that only works at the shortest delay should be rejected. No source gave a measured Solana memecoin landing delay.

### 2. Label every recorded coin, not only the ones bought (NEW on top of existing parts, effort medium)

What: `curriculum.rs` learns only from positions taken, a few dozen to a few hundred a day, chosen by the current gates. The recorder (`recorder.rs`) already stores far more coins. Give every recorded coin a fixed set of decision points (for example age 60 s, 180 s, 600 s, and curve progress 10%, 25%, 50%) and at each one store (features, outcome). Outcome = "triple barrier": which comes first, +X% or -Y% or T seconds, computed with the real fee model and delay. Also store max rise, max fall and final net return.

Why: more samples, including the coins the bot refused, so it can measure what each gate costs or saves. `learning.rs` near-miss tracking already does this for one gate at a time; this does it for everything.

The catch: rejected coins are unsubscribed (`trader.rs` `release_feed`, called from many places in `engine.rs`), so their recording stops at rejection and there is nothing to label. Unless the feed runs in all-trades mode, keep a random sample of rejected coins subscribed for the label horizon, inside the Helius daily budget (`credits.rs`). Recordings also lack holder, RugCheck, X and metadata features, so train this model on trade-derived features only (or log the others at decision time); feeding it blanks that are filled in live would mislead it.

Expected: much faster learning; no win rate gain by itself. Effort is at the high end of medium.

How: new `engine/src/labels.rs` that reuses `backtest.rs` (`run_position_core`, `curve_at`) and `curriculum::vectorize`; new table in `db.rs`; run it in the low-priority background like the Lab. Train in time order and leave a gap (at least T) between train and test so outcomes do not leak. Recordings skip coins with feed gaps already.

Kill test: if a model trained on all coins cannot beat "buy at random" on the newest 25% (lower 95% bound of the gain above 0), say so and do not turn filtering on.

### 3. Add a random-entry control lane and count the number of tries (NEW, effort small)

What: a paper lane that buys a random coin that passed the hard Scam Shield checks, at a random age in the same window as the real lanes, with the same size and a fixed standard exit. Every lane is then shown as "lane minus control" over the same hours.

Why: without it, a good day in the market looks like a good rule. `explorer` is not random in this sense (it has its own entry conditions). With 22 lanes plus twins, also state in the leaderboard how many variants were tried, and require a second, later holdout before calling any lane good (or tighten the bootstrap bound, for example 99% when picking the best of many).

Expected: no direct win rate gain; fewer false winners.

How: `strategies.rs` or `setups.rs` (seeded `curve::Rng`), `backtest.rs` `LANES`, `leaderboard.rs`, `stats.rs`.

### 4. Fix two cost settings (FIX, effort small)

a. Post-graduation pool fee is far too low. `config.rs` `PostGradBoost` default `pool_fee_pct_per_side: 0.25` (no override in `config.json`). The official fee table (pump-public-docs `docs/fees.png`) charges 1.25% per side on a canonical PumpSwap pool from 0 to 420 SOL market cap and 1.20% from 420 to 1470 SOL. A coin graduates at about 411 SOL market cap, so the paper lane is about 1% per side too cheap. How: tiered fee by market cap in `boost_lane.rs` (the table has 25 tiers; only the first few matter here). Official.

b. PumpPortal fee. Their fee page (read 2026-12-23) says 0.5% per Local trade and 1% per Lightning trade. `config.json` uses 1.0%. A live app that signs with its own key would use Local, which lowers the round trip cost by 1 percentage point. Keep 1% until the live path is chosen, but label it "Lightning rate" and add a Lab run at 0.5%. Official.

Confirmed correct: the bonding curve fee of 1.25% (0.95 protocol + 0.30 creator) and the 85 SOL graduation level for standard SOL coins (the initial reserves 30 SOL, 1.073B virtual and 793.1M real tokens give 85.0 SOL).

### 5. Give the model the features it lacks, and separate the exits (EXTEND, effort medium)

Why: in `curriculum.rs` the 32 features have no launch-group numbers, and the label is "net profit under whatever exit that lane uses" with no lane or exit feature. A coin can be a "win" for one lane and a "loss" for another with identical features. Code.

How: (a) with item 2, use one standard exit for the label; otherwise add lane family as a feature. (b) Add from data already computed in `shield/launch.rs`, `shield/rules.rs` and `signals.rs`: launch-group supply %, launch-group pull SOL, creation-slot buys, top-3 buyer share of SOL, spread of trade sizes, creator sold %, and volume growth (last window over first window). (c) Bump `FEATURE_VERSION`; this throws away the saved model, so retrain from the item 2 table at once.

Support: a study of early rug prediction used only the first five minutes of trading (arXiv 2608.20271, snippet). The MELT dataset paper builds 122 pre-migration features around bundles and early concentration (arXiv 2602.13480, snippet). Neither gives a number I could verify.

Expected: better ranking of coins if the features carry signal; unknown until the holdout.

### 6. Test an upper limit on buys over sells (TUNE, effort small, weak evidence)

Own analysis of the Erin-Blockchain dataset (28,327 launches, 27 Jul to 25 Sep 2026, CC BY 4.0), with a serious data problem found while checking it: in 37% of rows buy volume is at least 10 times sell volume, and in 36% to 69% of rows (depending on the SOL price, which the file does not give: 400 to 80 USD assumed) net buying is more than the roughly 85 SOL a bonding curve can absorb. The data card says AMM trades are excluded, so either that is wrong or the buy and sell fields are. Do not trust the raw table.

With the impossible rows removed (SOL price assumed 150 USD, 13,131 rows left), share of coins whose peak between minute 15 and hour 5 was at least 2x the minute-15 price:

| buys/sells count, first 5 min | launches | reached 2x | first half | second half |
|---|---|---|---|---|
| under 1.1 | 1,591 | 33.5% | 33.6% | 33.3% |
| 1.1 to 1.5 | 4,394 | 31.7% | 34.8% | 27.8% |
| 1.5 to 2 | 2,708 | 33.9% | 38.3% | 28.5% |
| 2 to 3 | 1,579 | 31.4% | 36.1% | 25.3% |
| 3 and up | 2,859 | 23.1% | 23.1% | 22.8% |

At 80 and 250 USD per SOL the 3-and-up group is also the worst. Below 3 there is no useful difference, so requiring 2 or more (as the momentum entry and attention lanes do) neither helps nor hurts here, but very one-sided buying is worse. Volume growth over minutes 5 to 15 shows little effect after filtering, except that coins whose volume stopped (under 1.05x, only about 200 rows) did badly.

Other limits: only coins already near $15,000 market cap at minute 15; the label is a peak price, not money you could take; its entry is later than ours; removing high net buying also removes many graduated coins; nothing was checked against chain.

Expected: possibly a small gain from skipping one-sided launches. How: add a Lab variant with an upper cap of 3 on the ratio in `picker.rs` and `setups.rs`. Kill test: capped version not better than current on the newest 30% of recordings.

### 7. Exit when the launch group sells (NEW exit rule, effort small to medium)

What: sell when wallets that bought in the creation slot or the next one start selling (for example they have sold more than 25% of what they held since our entry).

Why: `exits.rs` already sells on any creator sell, whale sells and three big sells in 10 s. The launch group is measured at entry (`shield/launch.rs`) but not watched afterwards. Studies describe bundles as the main insider profit source (Bitquery, snippet: developers and bundles made at least 18 times what snipers made) and most sharp collapses on the curve as one selling wallet, often the creator, within tens of seconds (arXiv 2610.41597, snippet).

Blind spot: a secondary summary of the Bitquery work says that since July 2026 bundled wallets often pass tokens to other wallets that do the selling (snippet, not checked on Bitquery itself). Trade events do not show transfers, so creator-sell and launch-group checks can be dodged. Log how often a collapse happens with no flagged seller, to measure this.

Expected: smaller losses on some collapses; a sell within seconds may still be too late.

How: keep the launch-group wallet set on `position.rs`, check in `exits::evaluate`, add as a twin exit first (`twins.rs`, `backtest.rs` `ExitSet`). Kill test: twin with this exit does not beat the lane's own exit over 100 or more trades.

### 8. Stop cutting the exit comparisons short (FIX of a bias, effort small)

`twins.rs` sells every still-open twin when the real position closes and marks it truncated. That favors exits that act early, as the file itself says. How: keep following twins until their own exit or a fixed horizon (the feed and curve data are already there while the coin is watched), or compute exit comparisons from the item 2 recordings instead, where nothing is cut.

Expected: a fairer choice of exit; no direct win rate change.

### 9. Speed to graduation and launch concentration as measured vetoes (EXTEND, effort small)

- In a 1-in-32 sample of launches (30 Oct to 5 Nov 2026, avasis-ai, a vendor's free sample) the median graduation time was 36 s and 52% of graduations took under 60 s. Coins where 60% or more of supply was bought in the first 2 slots graduated 91% of the time (75 coins). Own analysis.
- In 4,834 pump.fun graduates (memelaunch, 16 Oct to 30 Nov 2026), fast graduations did worse afterwards. Across all launchpads in that set (93% pump.fun), coins graduating under 60 s after mint stayed above -50% after one hour 23% of the time, against 31% for the rest.
- The two sets disagree sharply on how common graduation under 60 s is (52% against 14%). memelaunch finds coins through Jupiter's top lists, so its sample may be biased.

So "graduated" is not "good". For `grad-confirm` and `deep-sprint`, log seconds since creation and launch-group supply for every trade and twin-test a minimum coin age. The existing 40% launch-group block (`shield/launch.rs`) already covers part of this. Do not use graduation as a learning label.

Expected: fewer bundled coins in the two lanes; effect size unknown.

### 10. Keep the post-graduation lane off (no work)

memelaunch, 5,193 graduates, first price seen about 30 s after graduation: median return -6% at 5 minutes, -46% at 15 minutes, -81% at 1 hour; 43% above entry at 5 minutes. With 2.5% or more round trip cost (item 4a) the median trade in `post-grad-boost` loses. It could still work if the BOOST effect is strong, but it needs item 4a first and its own observed boosts. Source data quality unverified.

### 11. Watch for protocol changes while running (EXTEND, effort small)

- `engine.rs` reads the pump `Global` fee fields once at start. News reports say a 1% Block0 fee started 2026-12-04 (snippet), while the official docs commit of 2026-11-28 said the rate was 0 "until further notice". The engine takes the live value, so this is handled, but re-read it every hour or so. It only affects buys in a coin's creation slot, which no lane makes.
- `pump.rs` `decode_trade_event` can also read `fee_basis_points` (byte 161) and `creator_fee_basis_points` (byte 209) from each event (offsets worked out from the official IDL; verify against a live event). Use as a drift alarm: warn if observed fees differ from the model.
- New official features to check against the parser: fees now stay in the curve account on v3 trades (make sure real SOL is read from the reserve field, never from account lamports), and a v3 buy that completes a curve emits an extra `PostCompleteBuyEvent` (matters only at graduation).

Expected: no win rate change; protects against paper results silently drifting from the chain.

### 12. Small things, mostly "do not"

- No time-of-day gate: the 2x rate in the Erin data moved only between 25.7% and 28.5% across six 4-hour blocks. Own analysis.
- Do not train our model on public datasets. Their features, windows and labels differ. Use them for base rates and to choose which hypotheses to test.
- `deployers.rs` already builds creator history from our own events. In the avasis sample first-time creators graduated 3.3% of the time against about 1% for repeat creators, which supports the existing screen. Graduation is a weak label (see item 9).
- SPEC 7d says the holder node calls are not built. `holder_checks.rs` exists and `engine.rs` calls it, so the SPEC text is out of date.
- Trailing stops, time stops and partial take-profits: nothing new found beyond `docs/research-round2.md`. Decide them with items 2 and 8 on our own data.

## Suggested order

1, then 4, then 3 (all cheap and they change every later number). Then 2 and 5 together. Then 6, 7, 8, 9 as Lab or twin tests.

## Reference repos (read only)

Stars and dates from the GitHub search API on 2026-12-23. "Trust" is a judgment from metadata and README, not a code audit. Do not run their code. The data files I analyzed were read with my own scripts.

| repo | stars | use | trust notes |
|---|---|---|---|
| pump-fun/pump-public-docs | 499 | fees, IDLs, account and event layouts, protocol changes | official organization, pushed 2026-11-27, no license file. Read in part |
| git-disl/MELT (formerly MemeTrans) | 45 | feature ideas and labels for high-risk launches | university lab organization, license not standard; raw data is on Google Drive (not downloaded) |
| DeFiLabX/SolRPDS | 9 | rug pull dataset (liquidity pools, not the bonding curve) with a paper | CC BY 4.0 per README; limited fit for us |
| Erin-Blockchain/solana-pumpfun-launches | 0 | 28,327 launches, 15-minute features and peak label | CC BY 4.0, new account, one upload, unverified; filtered sample |
| tekun/memelaunch | 0 | 5,417 graduations with price path after | MIT, new account, unverified; its scripts and vendor folder were not read or run |
| avasis-ai/pumpfun-launch-data | 0 | 7,430-launch sample with bundle and sniper counts | free sample of a paid product, custom license, some columns are empty or only filled for graduates |
| SquelchAlerts/pumpfun-graduates-data | 0 | base rates: 1.37% graduate; 82% of graduates had no volume after 5 to 8 days | promotes a Telegram bot: use the numbers only, do not use the bot |
| rpcpool/yellowstone-grpc | 1032 | only if the feed is ever upgraded to gRPC streaming | established company, AGPL-3.0, needs paid infrastructure; not needed now |

Also read: PumpPortal's fee page at pumpportal.fun/fees (website, not a repo).

## Rejected repos

Judged on the search listing (name, description, age, stars), not on a code audit. The SPEC section 3 do-not-use list still applies and is not repeated here.

| repo | reason |
|---|---|
| willho/fingerprinter-dataset | ships a 428 MB database dump; restoring an unknown dump can execute code |
| Solid-Sea/pump-gold-dataset | features are totals over a coin's whole life (they leak the outcome); the source dataset is not named and full scripts are only on request |
| 0xfnzero/solana-program-idls | same owner as SDKs the SPEC bans as dependencies; the official IDLs cover our need |
| Dennim89/pumpfun-stream | 0 stars, new account, nothing we do not already have |
| BaileyOnBlockchain/Gary-solana-sniper-bot | sniper bot that trades with a wallet key |
| Robin404e/solana-lore-sniper-bot | sniper bot, "high win-rate" pitch, 0 stars |
| agricoin8-debug/UNISOL | sniper bot, 0 stars |
| mooncitydev/Solana_PumpSwap_Bot | swap bot with keyword-style description |
| cookinfun/cookin-python, cookinfun/cookin-node | clients for a paid third party data service |
| trencherzzz/pumpscan | 0 stars, third party verdict tool |
| Bangzo1708/pump-fun-bot-sprint-1 | AI-built bounty entry, tiny result |
| m3n4ce-dev/meme_traderv1, Shoestring-dev/albatross-oss, DimeDataCloud/trading-bot, Mikodesteam/outrider | small trading bots, no verified results, nothing needed from them |

## Sources

Official (read): github.com/pump-fun/pump-public-docs (README, docs/FEE_PROGRAM_README.md, docs/fees.png, docs/BLOCK0_TAX.md, docs/SYNTHETIC_MIGRATION.md, idl/pump.json); pumpportal.fun/fees.

Seen only as search summaries (open them before relying on numbers):
- https://arxiv.org/abs/2608.20271 Catching the Rug: early prediction of fraudulent Solana memecoins
- https://arxiv.org/abs/2602.13480 MELT / MemeTrans
- https://arxiv.org/abs/2602.14860 Predicting the success of new crypto-tokens: the pump.fun case
- https://arxiv.org/abs/2609.10246 Meme Coin Factories
- https://arxiv.org/abs/2610.39458 Early-buyer groups and fast-wallet teams on pump.fun
- https://arxiv.org/abs/2610.41597 Serial rug-pull-like exits on pump.fun
- https://arxiv.org/abs/2611.11436 Team-following profitability (hindsight gains depend heavily on unsold marks: a reason not to copy teams)
- https://arxiv.org/abs/2611.13342 Early rug pull detection on Solana
- https://bitquery.io/investigations/pump-fun-snipers-bundles
- https://www.tokenpost.com/news/business/68851 Block0 fee of 1%
