# Claude Trader Chrome extension

An optional add-on for the Claude Trader desktop app. Paper trading only.

What it does:
- Side panel: balance, P/L today and total, open positions, activity, "What it learned", kill switch (with a confirm) and Resume.
- Toolbar badge: today's P/L (green or red), or the number of open positions. Pick which in the side panel.
- Coin card on pump.fun coin pages and dexscreener.com/solana pages: Scam Shield result, score and what the bot is doing with the coin (held, watching, skipped, blocked). "Check this coin" runs a scam check only. It never buys. The bot trades only by its own rules.
- Alerts (buy, sell, daily loss limit, kill switch, engine offline), each with an on/off toggle.
- X Monitor (optional, off until the app turns it on): reads the X (Twitter) page a coin links to, in one background tab, with a spare logged-in X account. Read-only. See below.
- Tabs: opens the Dexscreener chart of each coin the bot buys and reuses tabs that are already open. It closes the tabs it is not using (see "Bot tabs" below). It only closes tabs it opened itself.

## Install (once)

Chrome does not allow apps to install extensions for you, so this is by hand. It takes about a minute.

1. Get the folder. In the Claude Trader app open **Settings > Startup and browser > Install the Chrome extension** and press **Show the extension folder**. This is the STABLE folder (`chrome-extension` inside the app's data folder, shown in Settings > Storage; by default `%APPDATA%\app.claudetrader.desktop\chrome-extension` on Windows and `~/Library/Application Support/app.claudetrader.desktop/chrome-extension` on a Mac). Load the extension from THIS folder, never from the install directory (`Program Files`), because the app updates the files in it and the path never moves. (Without the app: download the `claude-trader-chrome-extension` artifact and unzip it.)
2. In Chrome type `chrome://extensions` in the address bar and press Enter.
3. Turn on **Developer mode** (top right).
4. Press **Load unpacked** and choose the folder that holds `manifest.json`. On a Mac the Library folder is hidden: in the file window press Command+Shift+G, paste the folder path shown in the app, and press Open. The install steps are otherwise the same on Windows and Mac (Chrome for Mac is needed).
5. Click the puzzle icon in Chrome and pin **Claude Trader**. Click its icon to open the side panel.
6. In the app press **Get pairing code** (same Settings section). Type the code in the side panel and press **Connect**.

After that it connects by itself whenever the app is open. If the app is closed the panel says **Engine offline** and connects again when you start the app.

## Updates (automatic)

- At every start the app copies its bundled extension files into the stable folder, only when the bundled version differs. Files are written to a temp name and renamed, `manifest.json` last, the folder is never deleted and the manifest `key` (the pinned ID) is checked after the copy.
- When a connected extension is older than the files on disk, the app sends `reload`, the extension calls `chrome.runtime.reload()` (at most once per 2 minutes) and reconnects with the new version. The app shows "Extension updated to vX".
- If it comes back with the same old version, or reports a version that is not a version number, it is loaded from another folder. An extension that is NEWER than the files (the app is older than the extension) is not a wrong folder: nothing is shown and nothing is reloaded. The app says "Please reload the extension from the new folder once": remove it in `chrome://extensions`, Load unpacked from the stable folder, pair again.
- CI sets the manifest version to the app version (`0.1.<run>`).

## Status and pages

- The app's top bar shows "Extension connected" (green), "Extension not paired" (gray) or "Extension offline" (red). Click it for Settings > Startup and browser: versions, last heartbeat, **Test connection** (a ping through the extension with the latency).
- The side panel says "Connected to Claude Trader vX".
- Pages the bot needs: a Dexscreener chart per open position. pump.fun home and x.com are optional: the bot does not read the pump.fun tab (new coins come from the engine's own feed), and the X reader opens its own x.com tab for each job. Both show "Opens when needed" (state `standby`) without a tab, are not counted as missing and are never reopened by themselves. **Open missing pages** still opens them (x.com pinned, in the background). The app no longer opens pump.fun when it starts Chrome, because a tab it opens is not the extension's and could never be closed. The checklist shows Open, Missing, Logged out, Off or Opens when needed. Logic: `lib/pages.js`, tests `tests/pages.test.js`.

## Bot tabs

- The extension keeps a list of every tab it opened (`lib/tabkeeper.js`, in `chrome.storage.session`, so it survives a worker restart and ends with the browser session). Only tabs on that list are ever closed.
- A bot tab you interact with is handed over to you for good: it became the active tab, its window got focus while it was the active tab, or its address left the site it was opened for. Right before closing, the tab is looked up again and is not closed if it is active or on another site. A chart you open with the side panel's coin button is yours from the start.
- Dexscreener chart: closed when its position closes (Settings > Startup and browser > "Close a coin's tab when its trade closes", on by default). The 30 s sweep also catches a close the worker slept through.
- X reader tab: closed after N minutes with no X job (default 3), never while a job runs. The next job opens a new background tab.
- Other optional pages the bot opened (pump.fun home): closed after N minutes unused (default 10), unless the checklist needs them right now.
- "Close tabs the bot is not using" (on by default) and both timers are in Settings > Startup and browser. The side panel lists the bot tabs with "Close all bot tabs". Tests: `tests/tabs.test.js` (fake Chrome and clock).

## How it is kept safe

- **Fixed ID.** `manifest.json` holds a public `key`, so the extension ID is always `jihnmdnpkeglfhoombfjhdfbmiopnljj`. The app only accepts connections whose browser origin is exactly `chrome-extension://jihnmdnpkeglfhoombfjhdfbmiopnljj`. A website cannot set that origin, so websites cannot connect. (The `key` is only the public half. There is no private key in this repository, and none is needed to load the extension unpacked. If you ever publish it in the Chrome Web Store, Google uses its own key and the ID changes, so `EXTENSION_ID` in `engine/src/bridge.rs` and this file must be updated together. A test checks that the manifest key and the ID in the app agree.)
- **Local only.** The app listens on `ws://127.0.0.1:8766` (this computer only).
- **Pairing.** The app shows a one-time code (valid 10 minutes, works once). The extension swaps it for a random token and keeps the token in Chrome's extension storage. The app keeps only a hash of the token. Without the code or token the app sends nothing. Five wrong tries lock sign-in for a minute. **Unpair** in the app or in the side panel ends it.
- **No secrets.** The extension never receives the Helius key or anything else secret. It sees the same numbers the dashboard shows.
- **No trading power.** The extension can ask for a coin's verdict, ask for a scam check, press the kill switch and press Resume. There is no message that buys or sells, and the app refuses any other command (tested).
- **Page access.** The coin card only runs on pump.fun and dexscreener.com/solana and reads the page address and token links. The X Monitor scripts run on x.com only, and do nothing unless the background worker says the tab is the bot's own job tab, so your normal x.com browsing is never read.

## X Monitor (spare X account, no paid API)

The app queues the X pages it wants read (a coin's profile, post or community, and who follows it). The extension opens each one in one reused, unfocused background tab and sends back what the page showed.

Set up (once):
1. Make a **spare X account**. Do not use your main one. X bans automated reading and the account could get locked.
2. Log into x.com in the Chrome profile the bot uses.
3. Optional but it makes the score much better: with that account, follow a few hundred crypto KOLs. The score counts how many of them follow a coin's account (the page `x.com/<handle>/followers_you_follow`).
4. Keep the extension paired. In the app open Settings > X Monitor (on by default, with a pause button and the pacing numbers).

How it works and stays safe:
- `xhook.js` runs in the page (MAIN world, document_start, x.com only). It wraps fetch and XMLHttpRequest and copies x.com's own GraphQL answers by operation NAME (the id in the URL rotates): AboutAccountQuery (username changes, country, affiliate), UserByScreenName, UserByRestId, UserTweets, TweetDetail, CommunityQuery, CommunityTweetsTimeline, membersSliceTimeline_Query, moderatorsSliceTimeline_Query and followers_you_follow. About data is kept only if the page fetches it by itself while a profile loads; the extension never opens an About page to `xcontent.js`. It never changes a request. It never sends one.
- `lib/xparse.js` parses those answers defensively (X changes the shapes every few weeks) and reports drift. If nothing arrives in 14 seconds, `xcontent.js` reads the page text instead.
- **Read only.** Nothing here posts, likes, follows, types or clicks (a test scans the source). The app can only ask for four kinds of address: `x.com/<handle>`, `x.com/<handle>/followers_you_follow`, a post and a community. Anything else is refused.
- **Pacing** (`lib/xpace.js`): one page every 8 to 15 seconds (random), at most 120 pages an hour and 800 a day, the same page is not read again for 30 minutes. Never faster than 5 seconds. If X shows a rate-limit or lock page, or answers 429, the extension stops for 15 minutes, then 1 hour, then the rest of the day, and the app shows "X paused: account limited". A login page marks x.com as logged out and pages stop.
- The app, not the extension, builds the addresses, so a web page cannot make the extension open anything.

### Followed accounts (thesis source, not copy trading)

The app can also queue a read of a followed account's profile (a job with `follow: true`). The same runner handles it with three differences: the 30 minute cache is skipped (fresh posts are the point), an account is never read more than once in 10 minutes (hard floor in `lib/xpace.js`, whatever the app says), and the followed accounts get at most their share of the hour (40% by default, never above 60%; the app sends it with the settings). A refused read answers with the state `deferred` and opens no page. The result carries the account's recent posts (text, id, time). Still read only, still only the four address shapes. Tests: `tests/xmon.test.js` ("follow ...").

Not verified here: the real x.com (this sandbox cannot reach it). The parsers are tested on synthetic fixtures in `tests/fixtures` (made by `tests/make-fixtures.mjs`). The first real run is the real test. Community page operation names are guesses.

## Files

- `manifest.json` Manifest V3.
- `background.js` connection, badge, alerts, tabs.
- `content.js`, `lib/mint.js` the coin card.
- `sidepanel.html/.css/.js` the side panel.
- `lib/pages.js` the needed pages and the checklist (tested in `tests/pages.test.js`).
- `lib/tabkeeper.js` the bot tabs list and the idle closer (tested in `tests/tabs.test.js`).
- `lib/core.js` pure logic (tested in `tests/core.test.js`).
- `xhook.js`, `xcontent.js`, `xrunner.js`, `lib/xparse.js`, `lib/xjob.js`, `lib/xpace.js` the X Monitor (tested in `tests/xmon.test.js`). Run everything with `npm test` in this folder.

## Limits

- Errors: expected problems (app closed, tab gone, notifications blocked) never raise; they are logged with console.log and the last one shows in the side panel. While the app is closed Chrome still lists a "WebSocket connection failed" line per reconnect try (at most one every 30 s after the first few); that is Chrome's own message and harmless. Test: `tests/worker-errors.test.js`.

- Chrome only (version 116 or newer, for the side panel).
- The Dexscreener page layout is not under our control. The coin is found from the address, or from a token link on the page, or from Dexscreener's public API (`api.dexscreener.com`).
- Chrome puts a service worker to sleep when idle. The app pings it every 20 seconds and an alarm wakes it every 30 seconds, so it reconnects within about half a minute at worst.
