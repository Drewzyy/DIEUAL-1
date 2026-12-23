# Efficiency and learning research

Date: 2026-12-23. No code was changed and no third party code was run. Scope: free plan, paper mode, an all day laptop app.

How to read the evidence:
- "Source read" means the text was read directly (a file in a repo, or a page fetched).
- "Search excerpt" means a web search summary of the page. www.helius.dev is not allowed from this cloud session, so Helius pages could not be opened. Check money related numbers on the Helius dashboard before relying on them.
- "Estimate" is arithmetic done here, not a measurement.

## What is already right (do not rebuild)

- `credits.rs` matches what could be checked: 1 credit for a standard call, 10 for getProgramAccounts and DAS, 2 credits per 0.1 MB streamed (20 per MB), 1 per connection. Source read: helius-labs/core-ai `helius-plugin/skills/build/references/onboarding.md` (commit 683ad22, 2026-12-21).
- One open item: that file also says "10 credits: getProgramAccounts, DAS API, historical data", while a search excerpt of https://www.helius.dev/docs/billing/credits lists getTransaction and getSignaturesForAddress at 1. If the dashboard shows 10, `method_credits` undercounts backfill, funder and boost lane reads. getTokenLargestAccounts cost: not verified.
- Free plan cannot use Enhanced WebSockets (Developer, $49 a month) or mainnet LaserStream (Business, $499 a month). Standard logsSubscribe, accountSubscribe and slotSubscribe are available. Source read: same onboarding.md (its table starts at the $10 Agent tier; Free is the dashboard tier with 1M credits and 10 RPC requests a second).
- Already built: Thompson sampling allocator with exploration floor, bootstrap ranges, time ordered holdouts, RugCheck cache and limiter, credit throttle, cheap WebSocket prefilter, hidden window timer pause, one shared HTTP client, SQLite WAL.

## Ranked improvements: efficiency

Order is by expected gain for the effort.

### E1. Skip exit curve reads when silence already proves the price has not moved
- What: `trader.rs` `poll_curve_if_needed` reads the curve with getAccountInfo when no trade arrived for 5 s. A bonding curve only changes when a transaction touches it, and that transaction shows up in the coin's logsSubscribe. Open positions already hold a feed subscription (`hold_feed` in `trader.rs`). So while that subscription is confirmed (`sess.subs` in `rpc.rs`, or `program_sub` in all trades mode) and the socket is alive, silence means "same price". Read only when: the subscription is not confirmed, the socket reconnected after the last known trade, or as a safety read every 30 to 60 s (covers a dropped or truncated log).
- Why: estimate, each quiet minute of one held coin costs 30 credits for a real lane (2 s gap) and 15 for other lanes (4 s gap). One coin quiet all day at 2 s is 43,200 credits, more than the whole 25,000 budget.
- Where: `engine/src/trader.rs` (`poll_curve_if_needed`), `engine/src/rpc.rs` (expose "confirmed since" per mint), `engine/src/credits.rs` (safety gap; the "never slower than 10 s" rule in the module note would need rewording: the price is still current, only the confirming read is rarer).
- Impact: estimate, removes most exit read credits (up to about 90 percent of them). Actual share of the daily total is not known here: read `by_method` for getAccountInfo first.
- Effort: small to medium. Verify: count polls whose result differs from the last trade price (the existing drift log), which should stay near zero.
- Follow up: the remaining safety reads can be one getMultipleAccounts call for up to 100 curves (1 credit). Source read: core-ai `helius-mcp/src/router/description-text.ts` ("one account or up to 100 ... 1 credit"). Whether a JSON-RPC array batch is billed once or per call: not verified, so do not count on it.

### E2. Stop paying for the slot heartbeat
- What: the feed keeps `slotSubscribe` on as a liveness watchdog. Its messages are metered stream data.
- Why: estimate, about 135 bytes per message at about 400 ms per slot is about 216,000 messages, 29 MB and 580 credits a day (2 percent of budget), more if slots are faster.
- Where: `engine/src/rpc.rs` `feed_task` and `SlotWatch`. Send a WebSocket Ping every 5 s and require a Pong or any data within about 10 s; or subscribe to slots only after some seconds of silence and unsubscribe when data returns.
- Impact: estimate, up to about 580 credits a day. Effort: small. Caveat: that control frames are not metered is assumed, not verified. A ping proves the socket is open, not that the node still pushes, so the on demand slot subscribe is the safer variant.

### E3. Measure stream bytes per coin, then cut the expensive subscriptions
- What: record bytes per mint and per message type in the meter and show it in the resource line or "Why no trades".
- Why: at 20 credits per MB, 70 percent of 25,000 credits is about 875 MB a day, about 10 KB a second (the figure `prune` in `engine.rs` already uses). Stream data is probably the largest cost, but only a per coin count shows whether a few busy coins dominate.
- Where: `rpc.rs` `on_ws_text`, `credits.rs` `add_ws_bytes`, `engine.rs` prune (today it drops coins with fewest buyers; add a bytes per useful signal rank).
- Impact: unknown until measured. Effort: small. Note: replacing logs with accountSubscribe saves bytes but loses wallet identity and trade counts, which entries and exits need, so it only fits a price only watcher.

### E4. Route non urgent reads to the public RPC when the meter says Saving
- What: funder lookups, gap backfill and boost lane history use `https://api.mainnet-beta.solana.com` (`PUBLIC_RPC` already exists) with its own limiter, only when the level is Saving or Minimum. Never exit reads, never entry safety checks.
- Why: public limits are 100 requests per 10 s per IP, 40 per 10 s for one method, 40 connections, 100 MB per 30 s, and can change without notice; not meant for production. Search excerpt: https://solana.com/docs/references/clusters
- Where: `engine/src/rpc.rs` (second Limiter at about 3 a second), callers in `funder.rs`, `boost_lane.rs`, backfill.
- Impact: moves those calls off the credit budget (size depends on `by_method`). Effort: medium. Treat a 429 there as "undecided", the path `is_transient_node_error` already handles.

### E5. Close to tray and destroy the webview
- What: SPEC section 1 calls for a tray app, but no tray or close to tray handling was found in `app/src-tauri/src` (closing the window appears to end the app). Add a tray icon; on close, destroy the window and keep the engine running; recreate it on demand with the existing `WebviewWindowBuilder`.
- Why: the webview is normally the largest memory user in a Tauri app (general knowledge, not measured here). A destroyed window costs nothing to render.
- Where: `app/src-tauri/src/lib.rs` (RunEvent::ExitRequested, tray), `app/src-tauri/Cargo.toml` (tauri feature "tray-icon").
- Impact: estimate, tens to hundreds of MB while closed. Effort: medium. Measure with Task Manager before and after.
- Windows alternative for a minimised window: WebView2 `MemoryUsageTargetLevel = Low`, restore `Normal` on show. Microsoft says use either that or TrySuspend/Resume, not both, and Low may swap memory to disk. Search excerpt: https://learn.microsoft.com/en-us/microsoft-edge/webview2/reference/winrt/microsoft_web_webview2_core/corewebview2memoryusagetargetlevel . Tauri does not expose it directly (https://github.com/tauri-apps/tauri/issues/16618), so it needs `with_webview` plus Windows specific code.
- macOS: Tauri's `background_throttling` setting applies to macOS 14+ and iOS only, not Windows. Source read: tauri `crates/tauri/src/webview/webview_window.rs`. Leave the default, which lets the system throttle.

### E6. Discard idle bot tabs
- What: for dexscreener tabs the extension opened and is not using, call `chrome.tabs.discard(tabId)` instead of leaving them loaded until the sweeper closes them.
- Why: discard frees the tab's memory, keeps it in the strip and reloads it on activation; active tabs cannot be discarded. Search excerpt: https://developer.chrome.com/docs/extensions/reference/api/tabs
- Where: `extension/lib/tabkeeper.js`, `extension/background.js`. Do not discard the X reader tab during a job.
- Impact: estimate, a heavy chart page can be hundreds of MB. Effort: small. The user wants low tab load (memory note feedback_tab_management).
- Service worker: a WebSocket keeps an MV3 worker alive on Chrome 116+ if messages flow within 30 s (https://developer.chrome.com/docs/extensions/how-to/web-platform/websockets). The bridge already pings every 20 s (`bridge.rs`) and the manifest requires 116. No change needed.

### E7. Smaller runtime (low priority)
- What: Tokio defaults to one worker per CPU core (source read: tokio `runtime/builder.rs`). The app could pass a 4 worker runtime with `tauri::async_runtime::set`.
- Impact: estimate, a few MB and little CPU, since idle workers sleep. Effort: small. Check first that blocking SQLite calls on async threads do not stall exits with fewer workers. Do this only after measuring idle CPU.

### Data source limits (reference, no change needed)
| Service | Limit or price | Evidence |
|---|---|---|
| PumpPortal | New token and migration events free. Trade events need an API key, a wallet funded with 0.02 SOL, and cost 0.01 SOL per 10,000 messages. One connection only; bans expire hourly. | Source read: https://pumpportal.fun/data-api/real-time/ |
| DexScreener | About 300 requests a minute for pair and token data, 60 for profiles and boosts | Search excerpt, third party for the 300: https://docs.dexscreener.com/api/reference . The 30 address batch size: not verified |
| RugCheck | Free tier 3 requests a second on the vendor page; other sources say 1. The app uses 2 | Search excerpt, conflicting: https://rugcheck.xyz/api . Read the rate limit response headers |

## Ranked improvements: learning

### L1. Compare twins as pairs and stop cutting them short
- What: every twin shares the same entry, so judge "exit X minus the lane's own exit" per `pos_id` and bootstrap that difference. Today `twins.rs` `table` groups each exit separately. Also report the result with and without `truncated` rows, and ideally let an unfinished twin run on (up to its own max hold) after the real position closes.
- Why: pairing removes the coin to coin noise, which is much larger than the difference between exits, so fewer trades are needed. Truncation favours early exits (the module note says so itself).
- Where: `engine/src/twins.rs` (`table`, close path), `engine/src/stats.rs`.
- Impact: estimate, large gain in power at no network cost for pairing. Running on after close keeps a subscription longer, so bound it (a few minutes) and count the bytes.
- Effort: small for pairing, medium for running on. This is not an off policy problem: all exits are actually simulated on the same entry.

### L2. Correct for the number of things tried
- What: about 25 lanes, up to 8 exits each, repeated reviews and refits are each judged with an unadjusted 95 percent range. With 200 useless comparisons, a one sided 2.5 percent rule passes about 5 by luck (estimate, independence assumed).
- How: keep a small ledger of tests run. Turn each bootstrap into a one sided p value and apply Benjamini-Hochberg across the current family (all "best exit" claims, all promotions). Simpler first step: require the lower bound at 0.05 divided by the number of tries, with 10,000 resamples so the tail is resolved.
- Where: `engine/src/stats.rs` (return a p value), `twins.rs` (`best`), `learning.rs` (`promotion_verdict`), `allocator.rs` (`weigh` "winning").
- Why this and not Deflated Sharpe: the deflated Sharpe ratio corrects the best of N for selection and non normal returns (https://papers.ssrn.com/abstract=2460551) and backtest overfitting probability is https://papers.ssrn.com/abstract=2326253 (both search excerpts). BH is a few lines and fits the existing mean return test. BH assumes independence or positive dependence; e-BH works under any dependence but needs e-values (https://arxiv.org/abs/2009.02824, search excerpt).
- Impact: fewer false promotions. Effort: small.
- Related: the allocator recomputes the range after every trade, so a lane only has to look lucky once ("peeking"). A time uniform confidence sequence stays valid at every look. Reference code: gostevehoward/confseq (MIT). Effort: medium.

### L3. Resample by coin and day, not by trade
- What: lanes buy the same coins, so pooled rows are not independent. Use a cluster bootstrap (draw mints, or days, then take all their trades).
- Where: `stats.rs` new function; use it for the "all" lane rows in `twins.rs`, cross lane lessons in `learning.rs`, and the curriculum `gain_ci`.
- Why and impact: the current ranges are too narrow when trades cluster. Effort: small.

### L4. Let the allocator forget
- What: `alloc_load_points` loads every trade a lane ever made, and `posterior` weighs them equally. Weight each trade by 0.5^(age in trades / half life), start with a half life of 100 to 200 trades, and use the effective sample size (sum of weights) in the posterior and in the winning or losing test. Keep the exploration floor.
- Why: memecoin regimes change quickly. Discounted Thompson sampling: https://arxiv.org/abs/1707.09727 and https://arxiv.org/abs/2305.10718 (search excerpts).
- Where: `engine/src/allocator.rs` (`posterior`, `weigh`, `alloc_load_points`).
- Impact: faster reaction to a lane that stops working. Effort: small. Choose the half life by replaying `alloc_trades` in time order and comparing with no discount; keep no discount if it is not better.

### L5. Drift alarm with Page-Hinkley
- What: feed the model's log loss on each new trade (predict before update) and each lane's net return into a Page-Hinkley detector. On an alarm: write a note, trigger a refit on a recent window, and reset that lane's discounted stats to exploring.
- Why: cheap, constant memory, about 40 lines. Reference: online-ml/river `river/drift/page_hinkley.py` (BSD-3, source read). Its default threshold 50 suits large scale values; tune it on stored history, with mode "up" for loss and "down" for return.
- Where: `curriculum.rs` (`on_close` path), `allocator.rs`. Effort: small. Try this before ADWIN, which is more code.

### L6. Log the decision probability and score at entry
- What: at each paper entry store the model probability, the threshold tau, the strictness, the allocator weight and, where a choice was random, the probability of that choice.
- Why: this is the missing input for any later off policy estimate (inverse propensity or doubly robust) of a different entry gate or allocator. No propensity logging was found in `engine/src`. It also gives an honest prequential score and calibration curve from live data.
- Caveat: a fixed threshold has no overlap (below tau is never taken), so off policy estimates only work where the explorer lane or a small random pass rate takes such coins.
- Where: `learning.rs` `record_features`. Effort: small.

### L7. Teach the model about return size and recency
- What: the logistic model learns win or lose, but the goal is net return with fat tails. Try (a) sample weight by min(|return|, cap), (b) newer rows weighted more in `refit`. Accept a variant only if it beats the current model on the existing time ordered holdout gain.
- Where: `curriculum.rs` `OnlineModel::update`, `refit`. Effort: small. Impact: unknown until tested. Count each variant in the L2 ledger.

### L8. Calibration, only if probabilities get used as probabilities
- What: the filter uses a quantile cut (`tau_from_hist`), so calibration changes nothing there. If p is later shown to the user or used for sizing, fit sigmoid (Platt) scaling on held out rows. Avoid isotonic below about 1,000 samples (search excerpt: https://scikit-learn.org/stable/modules/calibration.html). Beta calibration (betacal/python) is an option; details not checked.
- Effort: small. Impact: low today.

## Reference repositories (read only)

Rules from SPEC section 3 apply: never add as a dependency, never run, never clone into this repo. Last commit dates and licence files were read on 2026-12-23 from a shallow clone in a temporary folder. Trust is judged on owner and licence; no source audit was done.

| Repo | Licence | Last commit | What to read | Verdict |
|---|---|---|---|---|
| https://github.com/helius-labs/core-ai | MIT | 2026-12-21 | credit costs, plan limits, WebSocket notes | Official Helius. Trusted for docs |
| https://github.com/helius-labs/helius-rust-sdk | MIT | 2026-12-20 | WebSocket reconnect and ping patterns | Official. Read only, not needed as dependency |
| https://github.com/helius-labs/laserstream-sdk | MIT | 2026-12-08 | only if a paid plan is ever chosen | Official. Not usable on Free |
| https://github.com/pump-fun/pump-public-docs | none seen | 2026-11-28 | curve and fee layouts | Official (already in SPEC) |
| https://github.com/online-ml/river | BSD-3 | 2026-12-22 | drift/page_hinkley.py, drift/adwin.py, bandit/thompson.py | Established project. Good reference to port from |
| https://github.com/VowpalWabbit/vowpal_wabbit | LICENSE file (Microsoft, Yahoo; BSD style) | 2026-09-28 | contextual bandit and off policy docs | Established. Ideas only |
| https://github.com/gostevehoward/confseq | MIT | 2026-11-22 | confidence sequences | Research code by the method's author |
| https://github.com/betacal/python | MIT | 2021-04-01 | beta calibration | Authors' code, old, small |
| https://github.com/tauri-apps/tauri | Apache-2.0 / MIT | 2026-12-23 | tray, window destroy, with_webview | Official |
| https://github.com/tokio-rs/tokio | MIT | 2026-12-23 | runtime builder | Official |
| https://github.com/GoogleChrome/chrome-extensions-samples | LICENSE file | 2026-12-22 | WebSocket keepalive sample | Official |
| https://github.com/scikit-learn/scikit-learn | COPYING file (BSD) | 2026-12-23 | calibration docs | Established |

## Rejected or postponed

| Idea | Reason |
|---|---|
| LaserStream or Enhanced WebSockets | Paid plans only (see above) |
| PumpPortal trade stream | Costs SOL and needs a funded wallet; logsSubscribe already gives the trades |
| Program wide subscription on Free | Already off by default for good reason (stream bytes) |
| Online gradient boosting, adaptive random forest | 32 features and few, noisy, non stationary trades: more variance, more memory, harder to explain. Revisit only if it beats the logistic model on the existing holdout with several thousand trades |
| Contextual bandit (LinUCB) over lanes | 25 lanes times features needs far more data than there is. Per market mode Thompson sampling already covers the main context |
| Vowpal Wabbit, River, or any ML library as a dependency | Large or Python; the needed pieces are small to write in Rust |
| Isotonic calibration now | Overfits at this sample size |
| Off policy evaluation now | No logged propensities yet (L6 first) |
| st-tech/zr-obp (off policy library) | Last commit 2022-11-04, Python |
| JSON-RPC array batching to save credits | Billing not verified |
| Third party bot repos | SPEC section 3 rules and do-not-use list |

## Suggested order

1. Measure: `by_method` and stream bytes for one day (E3).
2. E1, L1 pairing, L2, L3 (small, mostly arithmetic).
3. E2, L4, L5, L6.
4. E5, E6, then E4 if the budget is still tight.
