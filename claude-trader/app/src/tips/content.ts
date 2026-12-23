import type { Config } from "../types";

/** SPEC 11b item 28: live stays locked until this many paper trades. */
export const LIVE_MIN_PAPER_TRADES = 100;
/** pump.fun graduation target in SOL (the engine uses the same 85). */
export const GRADUATION_SOL = 85;

export interface Step {
  id: string;
  title: string;
  /** CSS selector of the dashboard area to highlight, or null for a centred card. */
  target: string | null;
  /** Heading text to look for inside .card h3 when the target is a card. */
  card?: string;
  what: string[];
  good: string;
  bad: string;
  todo: string;
}

export interface Entry { q: string; a: string[] }
export interface Topic { id: string; title: string; intro: string; entries: Entry[] }
export interface Term { term: string; def: string }

const secs = (s: number) => (s % 60 === 0 ? `${s / 60} minutes` : `${s} seconds`);

export function derive(c: Config) {
  const t = c.exits.tranches;
  const roundTrip = (c.fees.modelPumpFunPctPerSide + c.fees.pumpPortalPctPerSide) * 2; // % of size, before network and priority fees
  const ladder0 = t.map((x) => `sell ${x.sellPct}% at +${x.atPct}%`).join(", then ");
  const ladder = ladder0.charAt(0).toUpperCase() + ladder0.slice(1);
  const tail = 100 - t.reduce((a, x) => a + x.sellPct, 0);
  return { t, roundTrip, ladder, tail, hold: secs(c.exits.maxHoldSeconds) };
}

export function buildSteps(c: Config): Step[] {
  const d = derive(c);
  return [
    {
      id: "welcome", title: "Welcome. Here is what this app does", target: null,
      what: [
        "This app watches new coins on pump.fun, a site where anyone can launch a joke coin in seconds.",
        "It checks each coin for scams, scores the ones that look alive, and buys a few with pretend money. Then it sells within " + d.hold + ".",
        "You do not need to trade or click anything. The app runs on its own.",
      ],
      good: "Most days you will mostly watch numbers and read.",
      bad: "Do not expect big wins. Most memecoins lose money and many go to zero. This app is a test to see if a careful method can beat that.",
      todo: "Nothing. Skim the next few steps, then leave it running.",
    },
    {
      id: "take-every-trade", title: "Paper: take every trade it can", target: null,
      what: [
        "In paper mode this switch (on by default, in Settings) removes the daily loss limit, the daily trade limit, the stop after a losing streak and the pauses in a cold market. The practice lanes keep trading so they collect as many lessons as possible.",
        "Every strategy can buy the same coin on its own, and each trade is also followed with other exits (a 25 percent trail, a take-profit ladder, 50 percent out at 2x, a timed sell) on the same entry. The Strategy Lab table Same trade, different strategies shows which exit did best after fees.",
        "The kill switch, fees, break-even checks and Scam Shield still apply, and at most 40 positions are open at once so your laptop stays light. Live mode ignores this switch and keeps every limit.",
      ],
      good: "Many paper trades a day, and one exit clearly ahead of the others with a range above the lane's own exit.",
      bad: "Trusting a result from fewer than about 30 trades per exit. The what-if exits are estimates, not real fills.",
      todo: "Leave it on while you study. Turn it off in Settings to bring the normal daily limits back.",
    },
    {
      id: "mode", title: "Paper mode and the live lock", target: ".topbar .badge",
      what: [
        "The green PAPER badge means every trade is pretend. No real money, no wallet.",
        `Live mode stays locked until the app has made ${LIVE_MIN_PAPER_TRADES} paper trades and the results look good after fees.`,
        "Paper results look better than real ones. Real trades get worse prices, fail more, and compete with faster bots.",
        "The red Kill switch button (or Ctrl+Shift+K) stops all trading and sells every open position at once.",
      ],
      good: "PAPER badge in green. Profit after fees over many trades.",
      bad: "A red LIVE badge before you meant to switch. Or good paper profit from only a handful of trades, which is mostly luck.",
      todo: "Stay on paper. Do not go live until you have read the risk tips (Settings > Tips and help) and the results hold up.",
    },
    {
      id: "graph", title: "The agents and the network", target: ".graph-wrap",
      what: [
        "Each box is a small worker. Memecoin Monitor finds new coins. Scam Shield checks them. Token Picker scores them. Executor buys and sells. Hold Timer watches each trade and decides when to exit.",
        "Lines light up when one worker hands a coin to the next. Dots show status: green working, amber waiting, grey idle, red blocked.",
      ],
      good: "Memecoin Monitor green and lines pulsing now and then.",
      bad: "Memecoin Monitor red or amber for a long time. That means the coin feed dropped. It usually reconnects by itself.",
      todo: "Usually nothing. Click a box to read its last decisions.",
    },
    {
      id: "shield", title: "Scam Shield and why most coins get blocked", target: ".card", card: "Scam Shield",
      what: [
        "Scam Shield looks for tricks: the creator still holding a lot, hidden fees, bundled wallets, a creator who rugged before.",
        "Most coins fail a check. A high blocked count is normal and good. It is not a bug.",
        "A check that cannot finish in time also blocks the coin. The app prefers to miss a good coin than to buy a bad one.",
        "The one exception is RugCheck, a free outside website that rates coins. It is often busy or has not seen a brand new coin yet, so the app keeps asking it while it watches the coin. If it still has no answer, the app runs its own checks on the blockchain and, if every one passes, may buy at half the normal size. A RugCheck danger flag always blocks.",
      ],
      good: "Many blocks, with clear reasons listed.",
      bad: "Zero blocks over a long time, or every coin passing. That would be suspicious.",
      todo: "Nothing. Read the reasons if you are curious. Verdicts: LOW SIGNAL means no red flags found, ELEVATED means some, HIGH means serious.",
    },
    {
      id: "followed", title: "From accounts you follow", target: ".card", card: "From accounts you follow",
      what: [
        "Accounts you add (or accept from Auto-discover) are read at the same safe pace as everything else. When one names a live coin by address or ticker, or a theme that is an active meta, the app logs a thesis signal with a link to the exact post.",
        "A signal adds up to 6 points to that coin's score and lets the x-thesis paper lane look at it. It never buys the spike: the lane waits for a pullback or buys only in the first 2 minutes while the price moved little. This is not copy trading.",
        "Every account is judged on its own record: 30 minutes after a post, up 50% is a hit and down 50% is a miss. An account under a 30% hit rate after 15 judged signals is muted automatically, and you can press Unmute.",
      ],
      good: "A few accounts with a record of 10 or more judged signals and a hit rate above 50%.",
      bad: "Many signals marked Skipped (the coin already ran before the post) or an account muted automatically.",
      todo: "Add handles in Settings > X Monitor. The list starts empty on purpose, because nothing we researched justifies a starter account.",
    },
    {
      id: "funnel", title: "Why no trades? Where coins drop off", target: ".card", card: "Why no trades?",
      what: [
        "This card counts today's real coins at each step: seen, blocked by Scam Shield (with the top reasons), watched and scored, best score, and picked or bought.",
        "It also shows which rule stopped the best-scoring coins, so you can see whether the app is too strict, the market is quiet, or something is broken.",
        "If it says coins were watched but not one buy or sell was seen, the buy/sell data is not arriving. Look at the red bar at the top and at Settings > Connections.",
        "Last 60 minutes, below it, says in one sentence what most likely explains a quiet hour. Copy diagnostics report makes a text with no keys in it that you can paste or screenshot when you ask for help.",
      ],
      good: "Most coins stop at Scam Shield, a few reach scoring, and the best ones are stopped by a clear rule.",
      bad: "A red warning that no buy/sell data is arriving. Every coin scores 0 until that is fixed.",
      todo: "Add a free Helius key if the warning appears. Do not loosen the rules to force trades.",
    },
    {
      id: "picker", title: "Watchlist and the Token Picker score", target: ".card", card: "Watchlist",
      what: [
        "Every coin the app looks at shows up in the Watchlist, with a status and the reason.",
        `Coins that pass Scam Shield get watched for a minute and scored from 0 to 100. The bar to buy is ${c.observation.minScore}. The score uses buyers vs sellers, how many different wallets are buying, and whether price and volume are rising.`,
        `Even a high score must also pass entry rules, such as curve SOL between ${c.entry.curveSolMin} and ${c.entry.curveSolMax}.`,
      ],
      good: "A few coins reach a high score. Most score 0, because most new coins get almost no real buyers.",
      bad: "A high score is not a promise. It only means the coin looked active in its first minute.",
      todo: "Nothing.",
    },
    {
      id: "positions", title: "Open positions and the exit rules", target: ".card", card: "Open positions",
      what: [
        "An open position is a coin the app currently holds. You see entry price, current profit or loss, and the time left.",
        `Exit rules in plain words: ${d.ladder.charAt(0).toLowerCase() + d.ladder.slice(1)}. The last ${d.tail}% rides a trailing stop that sells if price falls ${c.exits.trailingStopPct}% from its peak.`,
        `Stop loss: at ${c.exits.softStopPct}% the app waits ${c.exits.softStopRecoverySeconds} seconds for a bounce, at ${c.exits.hardStopPct}% it sells at once.`,
        `Time limit: everything is sold after ${d.hold}, no exceptions. It also sells early if the creator sells, a whale dumps, or the coin is about to graduate.`,
      ],
      good: "Positions that close on their own within a few minutes, win or lose.",
      bad: "A position older than the time limit. That should never happen.",
      todo: "Nothing. Do not try to hold longer. Losses are small on purpose.",
    },
    {
      id: "perf", title: "P&L, win rate, profit factor, drawdown", target: ".card", card: "Performance",
      what: [
        "P&L is profit and loss in SOL, after all fees.",
        "Win rate is the share of trades that made money. A win rate under 50% can still profit if wins are bigger than losses.",
        "Profit factor is total wins divided by total losses. Above 1 means ahead. Below 1 means behind. Treat anything under about 30 trades as noise.",
        "Max drawdown is the biggest drop from a high point. It tells you how bad the bad stretches get.",
      ],
      good: "Profit factor above 1 after many trades, with a small drawdown.",
      bad: "Profit factor below 1 over 30 or more trades, or a drawdown that keeps growing.",
      todo: "Check once a day at most. Losing days are normal.",
    },
    {
      id: "fees", title: "Fees", target: ".card", card: "Fees paid",
      what: [
        `Every buy and every sell costs money. The app models about ${d.roundTrip.toFixed(1)}% for a round trip, plus a small priority fee and network fee.`,
        "On small trades these costs eat a big part of any gain. A coin has to rise a few percent just to break even.",
      ],
      good: "Fees small compared to profit.",
      bad: "Fees larger than profit. Then the method does not work at this size.",
      todo: "Nothing. The app already refuses trades where fees are too large.",
    },
    {
      id: "zero", title: "When nothing happens for a long time", target: ".card", card: "Open positions",
      what: [
        "0 trades for hours is normal. The app only buys when a coin passes every check and has a high score.",
        "Slow markets and strict rules mean some days have no trades at all. Do not loosen settings to force trades.",
        "If the status says the feed is down, check your internet and wait a minute.",
      ],
      good: "A few trades per day or none. Patience is the point.",
      bad: "Feed red for more than a few minutes.",
      todo: "Nothing.",
    },
    {
      id: "helius", title: "Add your free Helius key", target: ".nav",
      what: [
        "The app works without it, but the public connection drops often and misses trades. A free Helius key gives a steadier line.",
        "Get a free key at helius.dev, then Dashboard > API Keys. Copy it.",
        "In the app open Settings, then Connections (Simple view). Paste the key, press Save, then Test connection. You should see OK with a time.",
        "The key is kept in your computer's secure storage. It is never shown again, only its last four characters.",
      ],
      good: "OK with a time under about 500 ms.",
      bad: "An error message. The usual cause is a missing character when copying. Paste it again.",
      todo: "Do this once. It takes effect right away, no restart.",
    },
    {
      id: "learning", title: "What it learned", target: ".card", card: "What it learned",
      what: [
        "After each closed trade the app writes a short note with the real numbers: profit after fees, how long it held, why it sold, and how the coin looked when it was bought.",
        "Every 30 trades it looks for patterns. It only reports one if at least 10 trades back it up and the gap is large.",
        "A change is tried in a separate pretend lane first, on trades it has never seen. It is used only if those trades average a profit and the low end of the 95% range is above zero, so luck does not count. It can never loosen Scam Shield, raise trade size or loosen loss limits, and every change has an Undo button.",
      ],
      good: "Short notes with numbers, and few changes.",
      bad: "Many changes in a short time. That means the app is chasing luck. Use Undo.",
      todo: "Read it now and then. With no closed trades it says so.",
    },
    {
      id: "learningstage", title: "Learning stage: why it starts loose", target: ".card", card: "Learning stage",
      what: [
        "The bot makes very few trades on the real market, so it cannot learn from them. In paper mode, learning mode adds a small lane that takes many tiny pretend trades on coins that pass only the hard safety checks, and it loosens the picky entry rules of every lane a little.",
        "Every closed trade teaches a small model which coin features tend to win. Every 100 trades it checks the model on newer trades it never saw. Only when that check shows a real improvement does it tighten the rules one step. It can loosen again if the market turns cold or the check shows the filter hurts.",
        "Safety checks, trade size, fees and loss limits never change. Learning trades are shown on this card and are not part of your main profit and loss. Every change has an Undo button.",
      ],
      good: "Hundreds of learning trades a day, a strictness that creeps up slowly, and a model quality that says useful.",
      bad: "Strictness jumping around, or a model quality of no better than a coin flip for days. That just means there is nothing to learn yet. Nothing real is at risk.",
      todo: "Leave it on while you watch. Turn it off under Settings > Trading > Learning mode if you want every lane at its shipped settings.",
    },
    {
      id: "settings", title: "Settings and the i icons", target: ".nav", 
      what: [
        "Open Settings to see every rule as a number. Each row has an i icon.",
        "Click it for a plain explanation: what the setting does, what a good value is, and how to change it.",
        "The numbers were chosen from research. Paper mode is where they get tested. Changing them without knowing why usually makes results worse.",
      ],
      good: "Leave defaults alone while you learn.",
      bad: "Raising trade size or loosening stops after a loss.",
      todo: "Read a few i icons for fun. Replay this tour or read more under Settings > Tips and help (the ? button) any time.",
    },
  ];
}

export function buildTopics(c: Config): Topic[] {
  const d = derive(c);
  return [
    {
      id: "basics", title: "The basics", intro: "What is going on, in plain words.",
      entries: [
        { q: "How do I move what the bot learned to another computer?", a: ["In Settings, open Data folder and press Export brain. Copy the file to the other computer and press Import brain there. It works from a Mac to Windows and back.", "Keys, passwords and the Chrome pairing are never in the file, so save your keys and pair Chrome again on the new computer."] },
        { q: "What is pump.fun?", a: ["A site where anyone can create a coin in seconds, with no code and almost no cost. Thousands launch every day. Nearly all are jokes or scams."] },
        { q: "What is a bonding curve?", a: ["A formula that sets the price. Early buyers pay little. Each buy pushes the price up, and each sell pushes it down.", "There is no order book. You trade against the curve itself."] },
        { q: "What is graduation or migration?", a: [`When about ${GRADUATION_SOL} SOL has been paid into a coin's curve, it graduates. Its liquidity moves to a normal exchange pool (PumpSwap).`, "Few coins get there. This app sells before that point, so it never holds through the move."] },
        { q: "Market cap vs curve SOL", a: ["Curve SOL is the real SOL buyers have paid into the curve so far.", `Market cap is price times all coins. The app counts it in SOL (a new coin starts near 28 SOL), so the entry rule does not change when the dollar price of SOL moves. It is always bigger than curve SOL. The minimum is ${c.feed.minMarketCapSol} SOL.`] },
        { q: "What is a scalp?", a: [`A very short trade. This app holds for at most ${d.hold}. Quick trades mean many trades, and every trade pays fees.`] },
      ],
    },
    {
      id: "stocks", title: "Stocks (paper)", intro: "US stocks and ETFs alongside crypto. Pretend money only in this version.",
      entries: [
        { q: "What does Stocks do?", a: ["It watches about 20 large, busy stocks and ETFs plus up to 10 that gapped up in the morning, using Alpaca's free price feed. Nine strategies look at the same symbols and each takes its own pretend trades, so you can see which idea pays after costs.", "It never sends an order to any broker. Fills are simulated with the spread, a little slippage and the small stock fees (SEC and FINRA) on sells."] },
        { q: "How do I set it up?", a: ["1. Make a free Alpaca account at alpaca.markets. 2. Switch to the Paper account and generate API keys. 3. Paste the Key ID and Secret in Settings, Connections, Stocks, and press Save, then Test connection. 4. Turn Stocks on in the Markets box on the Dashboard."] },
        { q: "Why do the stock widgets go dim?", a: ["Every market has its own versions of the position chart, open positions, recent trades, P/L and equity, learning stage, strategies, watchlist and news. A small Crypto or Stocks tag marks each one. When the US stock market is closed (nights, weekends, holidays) the stock widgets dim and say when the market opens, and the crypto widgets move to the top because crypto trades all day. When the market opens they brighten and your saved order returns. Your saved layout is never changed by this.", "If you do not want the widgets to move, turn off Crypto takes over when stocks are closed in Settings, in the Stocks box. They still dim. If Stocks is switched off, the stock widgets are hidden, and Edit layout lists them so you can choose which ones to show once you turn Stocks on."] },
        { q: "Crypto mode and Stocks mode", a: ["Both can run at once. Each has its own pretend balance, trades and loss tracking. The Crypto switch stops new crypto trades when off (open ones are still managed). The Stocks switch stops the stock engine, and it disconnects when the market is closed.", "Money is Paper for both. Real money for stocks is locked until 100 stock paper trades have been reviewed, and it is not built yet."] },
        { q: "Why are there few trades some days?", a: ["The market is open 6.5 hours, and each strategy enters a symbol at most once a day. Expect far fewer trades than crypto. Paper mode takes every trade it can, with no daily loss stop (you can change this in Settings, Stocks)."] },
        { q: "What is T+1 and the day trading rule?", a: ["Stock sales settle the next trading day. In a cash account you cannot spend unsettled money, and the app respects that when the account type is Cash. The old pattern day trader rule and its 25,000 dollar minimum were replaced in 2026 by margin checks at the broker, so the app reads buying power instead of counting day trades."] },
        { q: "Is the free price feed good enough?", a: ["It covers one exchange (IEX), so volume, VWAP and relative volume are rougher than the paid feed, and some small stocks go quiet. The app treats a quote that stops updating as a possible halt and waits instead of selling at a made up price."] },
        { q: "Does news make it trade?", a: ["No. A headline gets a score from a fixed keyword list, fades over 30 minutes, and only counts if price and volume confirm. The app also records what the price did 5, 15 and 60 minutes later so you can see if the keywords predict anything. Most of the move usually happens in seconds, before a free feed arrives."] },
        { q: "Does it trade before the open and after the close?", a: ["Yes, on pretend money, for SPY and QQQ. Pre-market runs 4:00 to 9:30 am New York time. After hours runs 4:00 to 8:00 pm New York time, which is 1:00 to 5:00 pm Pacific (it ends at 5:00 pm New York after an early close). It trades at half size, only when the spread is under 0.05 percent and the quote is fresh, and every order is a limit order that must be marketable, so many setups will not fill. Only some strategies run there: VWAP reversion, relative volume momentum, after hours earnings drift and pre-market gap continuation. Opening range, gap and go, VWAP pullback and the last half hour strategy skip with a reason you can read on each lane.", "Day positions from the regular session still close before 4:00 pm unless you turn on Hold into after hours. Extended hours positions close by 7:55 pm (or 9:25 am for pre-market). Nothing is held overnight except the daily swing strategy. While an extended session is live the stock widgets stay lit with an Extended hours badge, and crypto takes over the main page only when the market is fully closed. The free feed is thin out there and the two extended strategies are untested guesses, so treat the results as practice."] },
        { q: "What is Time Travel?", a: ["After the US market closes (and Stocks is on) the app replays past trading days minute by minute through the same strategies, with the same fees and fill rules, so it can practice while you sleep. The results go into a separate replay ledger. They never change your paper balance, the top bar or the count of 100 trades to review. It favours the kinds of day it does worst on, including crashes and Fed days, and it only ever uses information from before the day it is replaying.", "It runs at low priority, at most 60 times real speed by default, waits while the laptop is on battery, and stops 30 minutes before the open. If extended hours trading is on, it waits for the whole extended day instead: it replays only between 8:00 pm and 4:00 am New York time and on weekends. You can change all of that in Settings, Stocks."] },
        { q: "What is Pattern memory?", a: ["After hours the app downloads years of SPY and QQQ history from Alpaca (free data), turns each 5 minute moment into a short list of numbers (trend, distance from VWAP, volume, gap, time of day, market breadth, a fear gauge, event days) and stores what happened next. Right now it finds the most similar past days and shows what usually followed.", "Matching like this often finds noise. So its vote (go bigger, go smaller, skip) is only applied to paper trades after a check on days it never saw shows it helps, repeated every week. Until then it is shadow only, and the widget says so. The event day table was written from memory and none of it is verified yet."] },
      ],
    },
    {
      id: "scams", title: "Scams and traps", intro: "What Scam Shield looks for.",
      entries: [
        { q: "Rug pull", a: ["The creator or insiders sell everything and the price collapses. Buyers are left holding coins nobody wants."] },
        { q: "Honeypot", a: ["A coin you can buy but cannot sell. The app tests this before buying once live mode exists. In paper mode this check is not available yet, and the dashboard says so."] },
        { q: "Dev sell", a: ["The creator sells their share. It is a strong warning. The app exits at once if it sees one."] },
        { q: "Bundles", a: ["The creator uses many wallets to buy at launch so the coin looks popular and spread out. In fact one person controls much of the supply. Blocked automatically."] },
        { q: "Snipers", a: ["Bots that buy in the first moments after launch, often with insider knowledge. They sell to later buyers. The app blocks coins sniped in the first block and never buys in the first minute."] },
        { q: "RugCheck", a: ["A free website that rates coins and lists the biggest holders. It is often down (HTTP 502), slow, or has not indexed a new coin yet. That says nothing about the coin, so the app retries after 3, 8 and 15 seconds while it keeps watching, and never treats an outage as a scam sign.", "If it still has no answer when a coin would be bought, the app uses its own blockchain checks: mint and freeze authority gone, no hidden Token-2022 tricks, no big holders, creator holding small, no first-block sniping, creator not on the blacklist. All must pass, and the trade is half size. A danger flag from RugCheck always blocks. Switch on Settings > Scam Shield filters > requireRugcheck to block every coin RugCheck cannot rate."] },
        { q: "Why is most of it blocked?", a: ["One security firm (Solidus Labs) flagged about 98.7% of pump.fun coins as showing pump and dump or rug patterns. pump.fun disputes the figure. Either way, most coins are bad, so blocking most is correct."] },
      ],
    },
    {
      id: "costs", title: "Costs and prices", intro: "Why small trades are hard.",
      entries: [
        { q: "Fees", a: [`The app assumes about ${d.roundTrip.toFixed(1)}% round trip (pump.fun ${c.fees.modelPumpFunPctPerSide}% and PumpPortal ${c.fees.pumpPortalPctPerSide}% (its Lightning rate) each way). The real rates may differ and are to be checked before live.`] },
        { q: "Priority fee", a: ["A small tip paid to get your transaction processed sooner. Too low and it may fail or arrive late. Too high and it eats the profit. The app caps it."] },
        { q: "Slippage", a: ["The gap between the price you expected and the price you got. On thin coins the price can move between your click and the fill."] },
        { q: "Why fees eat small trades", a: [`Fixed costs hit small trades hardest. The app buys ${c.risk.minTradeSol} to ${c.risk.maxTradeSol} SOL per trade and refuses a trade if the first profit target would not clear fees by a safe margin.`] },
      ],
    },
    {
      id: "risk", title: "Honest risk", intro: "Read this before you ever think about live mode.",
      entries: [
        { q: "Why do most memecoins go to zero?", a: ["There is no business behind them. Price depends only on new buyers showing up. When they stop, it falls. Insiders often sell first."] },
        { q: "Why paper profit does not promise live profit", a: ["Paper trades are simulated. The real world has slower fills, failed transactions, bots that react faster, and prices that move against you. The app adds delays, failures and fees to paper, but that is still a guess."] },
        { q: "Does this strategy really make money?", a: ["Nobody knows yet, and it may not. Small independent studies found that buying a brand-new pump.fun coin about a minute after launch and selling within minutes loses money on average after fees. These are small, unchecked write-ups, but they agree. About 8 in 10 new coins are dead within 5 minutes and only about 2 in 100 graduate.", "The paper lanes exist to measure it with real fills and fees. Judge the profit factor after 100 or more trades, never one good day. If no lane is clearly positive, the right answer is to stay on paper."] },
        { q: "Which strategy lane works? (Strategy Lab)", a: ["Probably most of them lose. Every lane (Momentum, Dip variant, Deep sprint, Graduation confirm, Early crowd, Breakout, Second wave, Sweep and reclaim, Break and gap, Momentum after proof, Dip reclaim, Attention early, Attention early clean, Quick scalp) comes from public write-ups, traders' public talk or our own guesses. None is proven. Sweep and reclaim and Break and gap are forex and futures ideas that have no proven edge on bonding curves; Momentum after proof and Dip reclaim are generic; no trader behind the others published exact rules.", "The Strategy Lab finds out on your own recorded data. Press Run on recorded data: it replays every lane with fills 1 s and 2.5 s late, fees and failed transactions. Only trust a lane marked Promising (CI above 0) with 30 or more trades, and remember the replay is an upper bound because it skips the network checks. A lane whose whole range is below 0 after 30 paper trades pauses by itself. All lanes are paper only.", "The four adapted lanes (Sweep and reclaim, Break and gap, Momentum after proof, Dip reclaim) skip a setup whose round-trip cost is over 20% of R, the distance to the stop. With today's fees that needs a stop about 40% away, so they trade rarely until you loosen Settings, Advanced, Strategies, Cost rule. Use Compare exits in the Lab to see three ways out on the same entries."] },
        { q: "Is scalping risky?", a: ["Yes. Many small trades mean many chances to lose and many fees to pay. A few bad trades can erase many small wins."] },
        { q: "How the app limits damage", a: [`Each trade is about ${c.risk.maxPctBankrollPerTrade}% of bankroll. While the daily loss limit is on, the app stops after a ${c.risk.dailyLossLimitPct}% loss in a day (you can turn it off in Settings; in paper mode losses are pretend), and each lane stops after ${c.risk.consecutiveLossStop} losing trades in a row. It holds at most ${c.risk.maxOpenPositions} coins at once.`, "These limits reduce losses. They do not make losses impossible."] },
        { q: "Kill switch", a: ["The red Kill switch button at the top (or Ctrl+Shift+K) stops all trading: no new buys, and every open position is sold now. It stays off, even after a restart, until you press Resume trading and confirm."] },
        { q: "The live lock", a: [`Live mode stays locked until ${LIVE_MIN_PAPER_TRADES} paper trades exist and results are positive after fees. Never put money in that you cannot lose.`] },
      ],
    },
    {
      id: "reading", title: "Reading the dashboard", intro: "What the numbers mean.",
      entries: [
        { q: "Token Picker score", a: [`0 to 100. The app wants ${c.observation.minScore} or more. It rewards more buyers than sellers, many different buyers, rising price and rising volume.`] },
        { q: "Exit rules", a: [`${d.ladder}. The last ${d.tail}% uses a ${c.exits.trailingStopPct}% trailing stop. Soft stop ${c.exits.softStopPct}%, hard stop ${c.exits.hardStopPct}%, maximum hold ${d.hold}.`] },
        { q: "Balance and P/L at the top", a: ["They add up every pretend lane (the shadow test lane is left out because it copies the main one). Point at Balance to see the P/L of each lane."] },
        { q: "Win rate, profit factor, drawdown", a: ["Win rate: share of winning trades. Profit factor: total wins divided by total losses, above 1 is good. Drawdown: the biggest fall from a high point."] },
        { q: "What is the 'Why no trades?' card?", a: ["A funnel of today's real counts: coins seen, blocked by Scam Shield, scored, best score, picked, bought. It shows where coins drop off and which rule stopped the best ones."] },
        { q: "The red 'No buy/sell data is arriving' bar", a: ["The app learns how a coin trades from the buys and sells it reads from the Solana network. If none arrive for 2 minutes while coins are being watched, every coin scores 0 and nothing can be bought. Settings > Connections shows trades read in the last minute, how many watched coins the server confirmed, the last trade and the last error. A free Helius key usually fixes it."] },
        { q: "How do I follow X accounts, and is that copy trading?", a: ["Settings > X Monitor > Followed X accounts: type a handle and press Follow, or accept a suggestion from Auto-discover. It is not copy trading: no wallet or trade is copied, a post is only a narrative signal worth at most 6 points, and the coin still passes Scam Shield and the lane's rules. Research found that following early buyers loses money, so accounts are judged on their own record only."] },
        { q: "Why only so few trades a day?", a: ["The funnel card shows trades per lane in the last 24 hours and which gate blocked the most coins. A lane with no trade for 6 hours may get its most-blocking entry gate loosened a little in paper mode, within the usual 20% limit, and you can revert it in Settings > Strategy Lab. Scam Shield, sizes and loss limits are never loosened. The target of 30 a day is a soft goal, not a limit."] },
        { q: "Why 0 trades for a long time?", a: ["Strict rules. It is normal and safe. Do not loosen rules to get action."] },
        { q: "The i icons", a: ["Open Settings and click i beside any line for a plain explanation. Settings opens on a short Simple view; press Advanced for the rest. The search box at the top finds any setting (press / or Ctrl+F)."] },
        { q: "How do I add my Helius key?", a: ["Get a free key at helius.dev, then Dashboard > API Keys. In the app open Settings > Connections, paste the key, press Save, then Test connection.", "It is stored in your computer's secure storage and shown only as 'saved, ends in ...ab12'. Remove key deletes it."] },
        { q: "How do I update the app?", a: ["Press the round update button (circular arrows) at the top right, or open Settings > About and updates and press Check for updates. When a newer version is ready, press Update and restart. The app closes any open paper position the normal way first, downloads the update, installs it and starts again by itself. Your settings, trade history and learning stay.","A small red dot on the button and an Update ready badge on Settings mean the app found a newer version in the background. It never installs by itself. If automatic updating fails, a link to the GitHub download page is shown."] },
        { q: "What are the Dip variant and Deep sprint lanes?", a: ["Extra pretend-only lanes that run next to the main one so their results can be compared, with their own stats. The Dip variant waits for a coin to fall 40 to 50% and recover. The Deep sprint buys a coin that filled fast and already holds 39 to 60 SOL in its curve, then sells before it graduates. The numbers behind the Deep sprint come from one tiny test and are unverified. Neither lane can ever trade real money."] },
        { q: "What is 'Watch all pump.fun trades'?", a: ["Settings > Connections. On, one data line carries every buy and sell on pump.fun, so the strategy lanes and the recording follow every coin for its whole life. Off (the default), the app reads only the coins it is watching.", "Helius counts this data, 20 credits per MB. All of pump.fun is about 25 GB a day, around 500,000 credits a day, while the free plan has 1,000,000 a month. Settings > Connections shows what your connection really uses."] },
        { q: "What is the market mode chip (Hot, Normal, Cold)?", a: ["The chip at the top of the dashboard is a risk dial. Every 10 minutes the app reads five things it already has: the SOL price over 24 hours and 7 days, how many coins launch per hour, how many coins get to 30, 50 and 85 SOL in the curve, the median peak market cap of recent coins against the last week, and the win rate of its own lanes. Each gives a cold point, a hot point or nothing, and the chip lists the reasons. A factor with too little data counts nothing and says so; the 7 day numbers need about a week of running.", "Cold means half the trade size, at most half the open positions in each lane and the riskiest lanes paused (the ones that buy very young coins). Hot means normal size, never above the maximum: the dial can only reduce risk. The mode is saved with every trade, so the learning loop and the Obsidian Days note can show how each lane did in each mode. The idea comes from Spyzer (read the conditions, slow market, do less) and from Monty and Insentos (fewer runners in a bear market). It is their stated rule, not a verified result."] },
        { q: "What is the Best strategy right now card?", a: ["About 25 paper lanes run at once. The allocator watches how each one does after fees and gives it a weight: how big its paper trades are and how many it may hold at once. The card names the lane whose results are best and safest to trust (the highest lower end of its 95% range), and lists the weight and the plain reason for every lane, for example Exploring: 12 of 30 trades, Winning: CI above 0, or Paused: losing.", "A new lane starts small and keeps trading until it has 30 trades. A lane that is clearly winning gets its full size, and one that is clearly losing is cut back or paused. This is kept for each market mode, so a lane can be good when the market is Hot and paused when it is Cold. Lanes that keep buying the same coins share one allocation so a coin never gets double the exposure. It only changes paper trades. You can turn it off or change the floor in Settings > Strategy Lab > Allocator, and a weekly Strategy league note goes to Obsidian."] },
        { q: "What are the launch boost, the deployer table, the exit sweep and the BOOST lane?", a: ["Launch boost: a Telegram link, the number of social links and an initial market cap over 30 SOL add up to at most 8 points of score. It never carries a coin over the bar by itself and it is not a lane. The study behind it says its own Telegram and market cap numbers are lower bounds.", "Deployer table: from our own create and migration events the app counts, per creator, launches, coins that reached the DEX and the rate. A proven creator (at least 5 launches, 5 bonds, 40% over all time and 50% over 30 days) gets a small boost, a creator with 5 launches and no bond is blocked, and the table says building until about 3 days of history exist. A creator who launched 2 other coins in the last hour is skipped. Any dev sell after we are in closes the trade.", "Exit sweep (Settings > Strategy Lab): tries 378 trailing, hard and time stops on a lane's replayed trades and only suggests a setting that stays better after a correction for trying so many. You do not apply it; the learning loop may test a move toward it, at most 20%, in the lane's test lane. The BOOST lane (paper, off) waits until a buy-and-burn after graduation has been seen on 3 coins. Block-0 fee impact compares coins before and after the pump.fun fee that starts on 4 Dec 2026. The app does not enter a coin because its early buyers look smart: a 2026 study found that following such groups lost money out of sample."] },
        { q: "What is a meta, a runner and a beta?", a: ["A meta is a theme that many coins copy at once (every coin is cyber security this hour). The Thesis Finder card lists the metas right now: 3 or more coins on one theme within 60 minutes and enough combined volume. The runner is the theme's coin with the highest market cap. A beta is a smaller coin of the same theme.", "The Meta beta lane buys a beta that is at most 10% of the runner's market cap, has rising buys and passes every scam check. It sells half at +100%, trails the rest 25%, stops at -30% and leaves when the runner has fallen 40% from its peak, because the meta is dying. The Meta runner dip lane buys the runner itself on a 40 to 50% dip. A vamp guard skips a coin when another coin of the theme matches the name or link better and is gaining. Ideas from Megga, Monty, Spyzer and Setuh, stated by them, not verified. TikTok and Instagram virality cannot be read by the app, so metas that start there are only seen once coins appear."] },
        { q: "What are the structure filter and the re-check?", a: ["Structure (Spyzer): on the 15 second candles the app looks for higher highs and higher lows (an uptrend) or lower highs and lower lows (a falling market). It is logged on every coin. The dip lanes only buy a dip while the last higher low still holds, so they do not catch a falling knife. You can turn it on for any lane in Settings > Strategy Lab.", "Re-check (Spyzer): every 30 seconds a slow lane asks again if it would buy the coin now. If it would now fail badly (under half of its entry bar) or the structure turned bearish, it sells half, once, and logs why."] },
        { q: "What are the trader presets?", a: ["The Setuh preset and the TJR and Insentos preset are sets of Axiom filters those traders say they use (minimum market cap, volume, age, dev and insider share, fees paid). A lane can run behind one in Settings > Strategy Lab. Two lanes, Momentum behind the Setuh preset and Momentum behind the TJR and Insentos preset, run the baseline momentum entry plus a preset so the Lab can compare them. The numbers are the traders' stated numbers, not a verified result."] },
        { q: "What is selling in pieces?", a: ["When one sell would move the curve price by more than 3%, the app sells it in pieces that each move it by about 1% or less, a few seconds apart and after buy trades when it can (Megga: never clip 50% at once, sell into buys). Urgent exits are never split. Our trades are small, so this rarely happens. The slippage it saves is logged."] },
        { q: "What is Recording?", a: ["The app saves every coin and trade it watches into small compressed files (Settings > Recording) so a strategy can be replayed offline later. It keeps 14 days by default and never sends the files anywhere."] },
        { q: "What does 'What it learned' show?", a: ["A note per closed trade of every lane, built only from recorded numbers. Each lane is reviewed after every 20 of its own trades (momentum 30). A review may propose one small change to that lane, tests it in a separate pretend lane, and applies it only if it wins. It also follows coins a lane turned down near a rule for 15 minutes and counts missed winners and dodged losers. Every change can be undone.", "If your Obsidian vault is connected, Claude Trader/Memory.md always shows what it learned, and you can write your own notes there. A Rules.md note can turn lanes on or off and add never-trade filters; the app shows what it understood in Settings > My rules and uses nothing until you confirm."] },
        { q: "What is the Obsidian vault connector?", a: ["Obsidian is a free note app (obsidian.md) that keeps notes as plain files in a folder called a vault. In Settings > Connectors you can point the app at your vault. It then writes readable notes into a Claude Trader folder there: one note per closed trade, per coin, per day, the lessons the learning feature found, and notable events such as the kill switch or a missed coin.","Notes contain only numbers and text the app really recorded, with [[links]] between them. The app never deletes your notes and never overwrites a note you wrote. Turn each note type on or off, or press Disconnect to stop. Backfill writes notes for trades that closed before you connected."] },
        { q: "Discord and webhook connectors", a: ["In Settings > Connectors you can have the app send messages out: a Discord webhook posts a coloured card (green for a win, red for a loss) with the numbers and a Dexscreener link; a generic webhook sends the same facts as JSON to Zapier, Make, n8n or your own server. Both are outgoing only.","Pick which events to send: buy, sell with P&L, daily summary, learning change applied, kill switch, daily loss limit, feed or RugCheck warnings, update installed. Every message says Paper results while the app is paper only, and contains only numbers the app recorded.","The webhook link or secret is stored in your computer's secure storage like the Helius key, shown only as a masked hint, and never goes into logs or config.json. Sending is paced and queued. If Discord or your server is down, the message is dropped after three tries and trading is never held up. Send test message checks the connection."] },
        { q: "What is X Monitor?", a: ["X Monitor checks the X (Twitter) page a coin links to. It uses the Chrome extension and a spare X account that is logged in to x.com. There is no paid X service. The extension opens one page at a time in a background tab, 8 to 15 seconds apart and never more than 120 an hour, and only reads. It never posts, likes, follows or clicks.","From what it reads it makes a community score from 0 to 100: how many well-known crypto accounts follow the coin's account (30), how real the engagement is (20), how real the replies look (10), how the followers grew (10), whether the account and handle look honest (10), a real X Community (10) and how far the source post reached (10). These weights are starting guesses and the app logs every part so they can be tuned.","The score adds at most 15 points to the coin's score and can never buy a coin alone. It can block a coin: a missing, suspended or private X account, a renamed or reused account, a famous post that never mentions the coin, bought followers, 30 percent bot replies, or a late copy of the same post. If the page could not be read in time, the answer is unknown. Unknown adds nothing and blocks nothing."] },
        { q: "How do I set up X Monitor?", a: ["1. Make a spare X account. Do not use your main account. X bans automated reading and the account could get locked. 2. Log into x.com in the Chrome profile the bot uses. 3. Optional but helpful: with that account, follow a few hundred crypto KOLs. 4. Keep the Chrome extension paired. Then open Settings > X Monitor. It is on by default and starts once the extension is paired and x.com is logged in. There is a pause button and the pacing numbers.","If X limits the account, the app shows X paused: account limited, and coins are scored without X until the pause ends."] },
        { q: "What is the Thesis Finder?", a: ["It finds the story behind each coin: the X post, account or community the coin links to, who wrote it, its reach, how old it was when the coin was made, and which copy of the story the coin is (first, second, and so on). When several coins launch from the same post or account within an hour, it shows that as a trending narrative. The first coin on a post usually gets the buyers, and later copies are mostly traps."] },
        { q: "What is the Chrome extension?", a: ["An optional add-on for Chrome. It shows your balance, open positions and the kill switch in a side panel, shows what the bot thinks of a coin on pump.fun and Dexscreener pages, and sends alerts. It can run a scam check on a coin, but it can never make the bot buy.", "Install it once from Settings > Startup and browser > Install the Chrome extension. It connects to the app only on this computer, with a code you paste once."] },
        { q: "How does the Chrome extension update?", a: ["Chrome does not update unpacked extensions. The app keeps a copy in a folder that never moves (inside the data folder, in chrome-extension; see Settings, Data folder) and refreshes it at every start when the version is new. Load the extension from THAT folder (Settings > Chrome extension > Install the Chrome extension > Show the extension folder), not from the install folder.","When the app sees an older extension connected, it asks it to reload and the app shows Extension updated to the new version. If it says Please reload the extension from the new folder once, remove the old extension in chrome://extensions, Load unpacked from the new folder and pair again. Only needed once."] },
        { q: "Can I rearrange the dashboard?", a: ["Yes. Press Edit layout above the widgets. Each widget gets a handle to drag it, Up and Down buttons, a Half or Full width button, W- and W+ buttons for the width in 12 columns, H- and H+ buttons for the height in rows (Auto goes back to the height of the content), a handle in the bottom right corner you can drag to resize, and a switch to hide it. Hidden widgets are listed at the top so you can show them again. Press Done when finished, or Reset to default to go back. The top bar and the kill switch always stay where they are. On a narrow window every widget is full width."] },
        { q: "Where does the app keep its files, and can I put them on D:?", a: ["Everything the app writes lives in ONE data folder: the database (settings, trades, learning), the paper trade logs and daily summaries (paper-logs), the raw feed recordings (recordings), the encrypted key file if your computer's secure storage is not used, the Chrome extension folder (chrome-extension) and the window cache (webview). The default is the app data folder on C:. Settings, Data folder shows the exact path and sizes.","To use another drive, open Settings, Data folder and press Move to another folder, then pick an empty folder such as D:\\ClaudeTraderData. The app closes open paper positions the normal way, copies everything, checks the copy, switches and restarts. Your old folder stays until you press Delete old copy. After a move, reload the Chrome extension once from the new folder (the app shows the steps).","Only a tiny pointer file stays on C: (it says where the folder is). Your Helius key and webhook secrets stay in Windows Credential Manager, which Windows controls. The app itself sits in its install folder: choose the folder on the installer's folder page. The installer remembers it, so updates go to the same place.","Chrome's own downloads are not the app's. They go where Chrome says. To change that, open chrome://settings/downloads in Chrome and press Change next to Location. The app cannot change it."] },
        { q: "What are the pages the bot needs?", a: ["pump.fun home, x.com (logged in with your spare account, for X Monitor) and the Dexscreener chart of each open position. Settings > Startup and browser lists each as Open, Missing or Logged out, with an Open missing pages button. Pages you switched off are not opened, and tabs that are already open are reused."] },
        { q: "Why does the app say auto-update isn't set up?", a: ["No signed release exists on GitHub yet. Add your signing key as the repository secret TAURI_SIGNING_PRIVATE_KEY (steps in Settings > About), run the build again, and the update button will work."] },
      ],
    },
  ];
}

export const GLOSSARY: Term[] = [
  { term: "VWAP", def: "The average price of the day weighted by volume. Many traders treat price above it as strength and below it as weakness." },
  { term: "Relative volume", def: "Volume so far today divided by the usual volume by the same time of day. Above 1.5 means unusually busy." },
  { term: "Opening range", def: "The high and low of the first 5 or 15 minutes after the market opens. A close above the high is a breakout." },
  { term: "Gap", def: "How far a stock opens above or below yesterday's close, in percent." },
  { term: "T+1", def: "Stock sales settle one trading day later, so the money is spendable the next day in a cash account." },
  { term: "RugCheck", def: "A free website that rates new coins. When it is busy or has no report yet, the app checks the coin on the blockchain itself and buys at half size." },
  { term: "X post / X profile", def: "A link to one post on X (Twitter) or to a coin's X account page. The app labels each link so you know which." },
  { term: "X Monitor", def: "Reads a coin's X page through the Chrome extension and scores its community from 0 to 100. It adds at most 15 points and can block copies, reused accounts and bot crowds." },
  { term: "Smart follower (KOL)", def: "A well-known crypto account that follows a coin's X account. The spare X account must follow a few hundred KOLs for this to work." },
  { term: "Allocator weight", def: "How much of its normal size and open positions a paper lane gets, from 5% (new or losing) to 100% (clearly winning), kept for each market mode." },
  { term: "Market mode", def: "Hot, Normal or Cold, read every 10 minutes from the SOL price, the trench and our own lanes. Cold halves the size and the open positions and pauses the riskiest lanes." },
  { term: "Meta, runner, beta", def: "A meta is a theme many coins copy at once. The runner is the theme's biggest coin, a beta a much smaller one. The vamp is a copy that tries to steal the story from the right coin." },
  { term: "Narrative", def: "Several coins launched from the same X post, account or community. The Thesis Finder shows these." },
  { term: "Helius", def: "A free service that gives the app a steadier line to the Solana network. You add a free key in Settings." },
  { term: "Test lane", def: "A separate pretend lane that tries a proposed change next to the normal one. The change is used only if its trades show a real average profit, not luck." },
  { term: "Bankroll", def: "The pretend money the app trades with." },
  { term: "Bonding curve", def: "The price formula on pump.fun. Buying pushes price up, selling pushes it down." },
  { term: "Bundle", def: "Many wallets controlled by one person buying at launch to fake interest." },
  { term: "Curve SOL", def: "Real SOL paid into a coin's curve so far." },
  { term: "Dev", def: "The creator of the coin." },
  { term: "Drawdown", def: "The biggest drop from a high point in your balance." },
  { term: "Graduation", def: "A coin fills its curve and moves to a regular exchange pool." },
  { term: "Honeypot", def: "A coin you can buy but not sell." },
  { term: "Lamport", def: "The smallest piece of SOL. One SOL is 1,000,000,000 lamports." },
  { term: "Liquidity", def: "How much money sits behind a coin so people can sell." },
  { term: "Market cap", def: "Price times all coins. A rough size of the coin, counted in SOL by this app." },
  { term: "Mint authority", def: "A key that can create more coins. It should be gone." },
  { term: "P&L", def: "Profit and loss." },
  { term: "Paper trading", def: "Pretend trading with real prices and no real money." },
  { term: "Priority fee", def: "A tip to get a transaction processed faster." },
  { term: "Profit factor", def: "Total wins divided by total losses." },
  { term: "Rug pull", def: "Insiders sell everything and the price collapses." },
  { term: "Slippage", def: "The difference between expected and actual price." },
  { term: "Sniper", def: "A bot that buys in the first moments after launch." },
  { term: "SOL", def: "Solana's coin. Prices and fees here are in SOL." },
  { term: "Stop loss", def: "A rule that sells when a trade is down by a set amount." },
  { term: "Take profit", def: "A rule that sells part of a trade when it is up by a set amount." },
  { term: "Trailing stop", def: "A stop that follows the peak price up and sells if price falls a set amount from it." },
  { term: "Win rate", def: "Share of trades that made money." },
];
