export interface Explain {
  label: string;
  what: string;
  good: string;
  how: string;
}

const e = (label: string, what: string, good: string, how: string): Explain => ({ label, what, good, how });

const EDIT_LATER = "Editing from this screen comes in a later version. For now the value is set in config.json and the app reads it at start.";

/** Sections in display order. Each key is a top-level key of config.json. */
export const SECTIONS: { key: string; title: string; blurb: string }[] = [
  { key: "mode", title: "Mode", blurb: "Whether the app trades pretend money or real money." },
  { key: "paper", title: "Paper wallet", blurb: "The pretend money used while practising." },
  { key: "feed", title: "New token feed", blurb: "Which new coins the app looks at." },
  { key: "filters", title: "Scam Shield filters", blurb: "Checks a coin must pass before it can be bought." },
  { key: "observation", title: "Watching window", blurb: "What a coin must show while we watch it before buying." },
  { key: "entry", title: "Buying rules", blurb: "The exact moment and conditions for a buy." },
  { key: "exits", title: "Selling rules", blurb: "When and how a position is sold. The main lane closes every position by its maximum hold time (5 minutes); other lanes have their own limits." },
  { key: "fees", title: "Fees", blurb: "The costs the app expects to pay on each trade." },
  { key: "paperFill", title: "Paper fill realism", blurb: "Makes pretend trades behave like real ones, including failures." },
  { key: "risk", title: "Risk limits", blurb: "Hard limits that protect your money." },
  { key: "xMonitor", title: "X Monitor", blurb: "How a coin's X community is scored and when it is blocked. Starting guesses from research." },
  { key: "marketMode", title: "Market mode", blurb: "The risk dial: Hot, Normal or Cold from the SOL price, the trench and our own lanes. Cold only reduces risk." },
  { key: "slicing", title: "Selling in pieces", blurb: "Big sells go out in small pieces, a few seconds apart, after buy trades." },
  { key: "strategies", title: "Strategy lanes", blurb: "Extra paper lanes tested side by side with momentum. Paper only." },
  { key: "stocks", title: "Stock paper trading", blurb: "Which stocks the pretend stock account trades. Starts focused on the two big index funds, SPY and QQQ." },
  { key: "learning", title: "Learning", blurb: "How the app reviews its own closed trades and tests changes." },
];

export const META: Record<string, Explain> = {
  mode: e(
    "Trading mode",
    "Chooses between paper (pretend money, nothing real is spent) and live (real money). The app only ever runs in paper mode until you approve live trading.",
    "paper. Stay on paper until you have at least 100 paper trades and the results look good after fees.",
    EDIT_LATER + " Live mode stays locked and needs a typed confirmation."
  ),
  "paper.bankrollSol": e(
    "Paper bankroll (SOL)",
    "How much pretend SOL the practice wallet starts with. Trade sizes and loss limits are worked out as a share of this number.",
    "10 SOL is a good round number. Use roughly what you would really put in later, so the practice results mean something.",
    "Type the amount of SOL you would be comfortable risking. Nothing real is used."
  ),
  "paper.maxLearning": e(
    "Paper: take every trade it can",
    "Practice mode only. When on, practice trading has no daily loss limit, no daily trade limit, no stop after a losing streak and no pauses in a cold market, so it collects as many trades as it can. Every strategy can buy the same coin on its own, and each trade is also followed with other exit styles to see which exit works best (see Strategy Lab, Same trade, different strategies). The kill switch, fees, break-even checks, Scam Shield and a cap of 40 open positions still apply. Live mode ignores this switch and keeps every limit.",
    "On. The losses are pretend, so the only cost is how busy your laptop is, and the cap of 40 open positions keeps that small.",
    "Use the switch in Settings. Turn it off to bring the normal daily limits back."
  ),
  "feed.minMarketCapSol": e(
    "Minimum market cap (SOL)",
    "Coins worth less than this many SOL are ignored. Market cap is the price of the coin times how many exist, counted in SOL so it does not shift when the dollar price of SOL moves.",
    "30 SOL. Every new coin starts near 28 SOL, so this skips coins nobody has bought yet. Do not go far above it: the chase rule blocks coins that already tripled (about 84 SOL).",
    "Raise it a little if you see too many dead coins. Keep it well under 84 SOL or no coin can pass both rules."
  ),
  "feed.launchpads": e(
    "Launchpads",
    "The websites where new coins are created that the app will watch. For now only pump.fun is supported.",
    "pump.fun only. It is the only one the app has been built and checked for.",
    "Nothing to set yet. More launchpads may be added in a later version."
  ),
  "filters.mintAuthorityRevoked": e(
    "Mint authority must be revoked",
    "If someone still holds the mint authority they can create unlimited new coins and crash the price. This rule blocks any coin where that power is still active.",
    "On. There is almost never a good reason to turn this off.",
    "Leave it switched on. This block cannot be overridden by hand."
  ),
  "filters.freezeAuthorityRevoked": e(
    "Freeze authority must be revoked",
    "If someone still holds the freeze authority they can lock your coins so you cannot sell. This rule blocks any coin where that power is still active.",
    "On. Turning it off risks getting stuck with coins you cannot sell.",
    "Leave it switched on."
  ),
  "filters.maxCreatorHoldingPct": e(
    "Max creator holding (%)",
    "The person who made the coin is called the creator. If they hold a big share, they can dump it on buyers. Coins above this share are blocked.",
    "10 percent or lower. Lower is safer.",
    "Type a percentage. Smaller numbers block more coins and keep you safer."
  ),
  "filters.maxInsidersPct": e(
    "Max insiders (%)",
    "Insiders are wallets that look connected to the creator, such as ones funded by the same source. If they hold more than this share together, the coin is blocked.",
    "20 percent or lower.",
    "Type a percentage. Lower is stricter."
  ),
  "filters.maxSingleHolderPct": e(
    "Max single holder (%)",
    "No single wallet may hold more than this share of the coin. One big wallet can crash the price by selling. The coin's own pool accounts are not counted.",
    "5 percent or lower.",
    "Type a percentage. Lower is stricter."
  ),
  "filters.maxTopHoldersCombinedPct": e(
    "Max top holders combined (%)",
    "The biggest holders together may not own more than this share. It catches coins where a small group controls most of the supply. Pool accounts are not counted.",
    "15 percent or lower.",
    "Type a percentage. Lower is stricter."
  ),
  "filters.excludeCurveAndPoolAccounts": e(
    "Ignore pool accounts in holder checks",
    "The coin's own pool holds a lot of coins by design. This setting leaves the pool out when the holder shares are added up, so the checks only look at real people.",
    "On. Without it almost every coin would look too concentrated.",
    "Leave it switched on."
  ),
  "filters.rejectDevSnipeFirstBlock": e(
    "Block if creator bought in the first block",
    "Some creators buy their own coin in the very first moment under another wallet to secretly collect a big share. This blocks coins that show that pattern.",
    "On.",
    "Leave it switched on. This block cannot be overridden by hand."
  ),
  "filters.rejectBundle": e(
    "Block bundled coins",
    "Bundling means many fake buyer wallets were set up by one person to make a coin look popular. This blocks coins that look bundled.",
    "On.",
    "Leave it switched on. This block cannot be overridden by hand."
  ),
  "filters.requireRugcheck": e(
    "Block coins RugCheck cannot report on",
    "RugCheck is a free outside service that rates coins. It is often down, slow, or has not seen a brand new coin yet. Off (default): the app keeps retrying it while it watches the coin, and if it still has no answer it runs its own checks on the blockchain (mint and freeze authority, hidden token tricks, biggest holders, creator holding, first-block sniping, creator blacklist). A coin that passes all of them can be bought, at half the normal size. A RugCheck danger flag always blocks, either way. On: a coin RugCheck cannot rate is blocked, which is stricter but skips about a third of all coins just because a free website was busy.",
    "Off. The app's own on-chain checks are strict, and half size limits the risk of the coins that skip RugCheck.",
    "Switch it on only if you want to buy nothing that RugCheck has not rated."
  ),
  "filters.requireCommunityChecks.minSocialLinks": e(
    "Minimum social links",
    "How many social links (website, X, Telegram) the coin's page must list. It is only a weak check, because links are easy to fake.",
    "1. It removes the laziest coins without being strict.",
    "Type a whole number. 0 turns the check off."
  ),
  "filters.requireCommunityChecks.requireImage": e(
    "Coin must have an image",
    "Blocks coins that have no picture. Real projects almost always have one. It is a weak check.",
    "On.",
    "Switch on to require a picture."
  ),
  "observation.minScore": e(
    "Minimum score",
    "While we watch a coin, the app gives it a score from 0 to 100. Only coins at or above this score can be bought.",
    "80. Higher means fewer but better trades.",
    "Type a number from 0 to 100. If the app never buys, lower it a little. If it loses too often, raise it."
  ),
  "observation.minUniqueBuyers": e(
    "Minimum different buyers",
    "How many different wallets must have bought during the watching window. Many different buyers is a healthier sign than a few wallets trading back and forth.",
    "5 or more.",
    "Type a whole number. Higher is stricter."
  ),
  "observation.minBuySellRatio": e(
    "Minimum buy to sell ratio",
    "Compares buying to selling. A value of 2 means there must be twice as much buying as selling.",
    "2 or higher.",
    "Type a number. Higher means you only join coins with strong demand."
  ),
  "observation.minPriceChangePct": e(
    "Minimum price rise (%)",
    "The price must have risen at least this much during the watching window, so we only buy coins that are already moving up.",
    "5 percent.",
    "Type a percentage. Higher waits for a clearer move."
  ),
  "entry.style": e(
    "Entry style",
    "The method used to decide the exact moment to buy. Momentum buys coins that are rising with strong demand. Other styles are: snipe, confirmation, dip-40pct and graduation-dip.",
    "momentum. It was the only style with any track record in the research.",
    "Type one of the style names. The dip style also runs in paper mode on the side so the two can be compared."
  ),
  "entry.minBuySellRatio": e(
    "Entry buy to sell ratio",
    "At the moment of buying, buying must beat selling by at least this multiple. This is one of the best early signs of a coin that keeps rising.",
    "2 or higher.",
    "Type a number. Higher is stricter."
  ),
  "entry.minUniqueBuyers30s": e(
    "Different buyers in last 30 seconds",
    "How many different wallets must have bought in the last 30 seconds. It shows demand is happening right now.",
    "5 or more.",
    "Type a whole number. Higher is stricter."
  ),
  "entry.requireRisingVolumeSlope": e(
    "Trading volume must be rising",
    "Requires that the amount being traded is growing, not shrinking. Growing volume means more people are arriving.",
    "On.",
    "Switch on to require growing volume."
  ),
  "entry.curveSolMin": e(
    "Pool size minimum (SOL)",
    "Each new coin has a pool that fills up as people buy. A pool that is too empty means the coin has not caught on yet. Coins below this are skipped.",
    "About 4 SOL. That still needs real money paid in, and the other entry rules still apply.",
    "Type a number of SOL. Lower lets in earlier, riskier coins."
  ),
  "entry.curveSolMax": e(
    "Pool size maximum (SOL)",
    "A pool that is almost full means the coin is close to the end of its run and has less room to rise. Coins above this are skipped.",
    "About 40 SOL.",
    "Type a number of SOL. It must be larger than the minimum."
  ),
  "entry.minHolders": e(
    "Minimum holders",
    "How many wallets must hold the coin. Very few holders means the coin is not spread out.",
    "15 or more.",
    "Type a whole number. Higher is stricter."
  ),
  "entry.maxCreatorSoldPctOfSupply": e(
    "Creator sale limit, share of all coins (%)",
    "The person who made the coin may sell a little without scaring the app off. This is the most they may have sold in the first minute, as a share of ALL coins that exist.",
    "1 percent.",
    "Type a percentage. Lower is stricter. Both creator limits must hold or the coin is skipped. Open positions are still sold at once if the creator sells."
  ),
  "entry.maxCreatorSoldPctOfHolding": e(
    "Creator sale limit, share of their own bag (%)",
    "The most of their OWN coins the creator may have sold in the first minute. Selling a big part of their own bag is a warning sign, selling a small part is usually fine.",
    "Under 25 percent.",
    "Type a percentage. Lower is stricter. Both creator limits must hold or the coin is skipped."
  ),
  "entry.minAgeSeconds": e(
    "Minimum coin age (seconds)",
    "The app never buys a coin in its first moments, because that is when bots and creators play tricks. It waits at least this long.",
    "60 seconds or more.",
    "Type a number of seconds. Lower is riskier."
  ),
  "entry.paperVariant.style": e(
    "Practice variant style",
    "A second buying method that only runs in paper mode, so we can compare it against the main style with no risk.",
    "dip-40pct.",
    "Type a style name. Live mode only ever uses whichever style wins in paper."
  ),
  "entry.paperVariant.minDipPct": e(
    "Variant minimum dip (%)",
    "For the dip variant: the coin must have fallen at least this much from its high before the app considers buying.",
    "40 percent.",
    "Type a percentage. It must be below the maximum dip."
  ),
  "entry.paperVariant.maxDipPct": e(
    "Variant maximum dip (%)",
    "For the dip variant: if the coin has fallen further than this it is probably dying, so it is skipped.",
    "50 percent.",
    "Type a percentage. It must be above the minimum dip."
  ),
  "entry.paperVariant.confirmVolumeExpanding": e(
    "Variant needs growing volume",
    "For the dip variant: only buy the dip if trading volume is growing again, which hints at a bounce.",
    "On.",
    "Switch on to require growing volume."
  ),
  "exits.tranches.atPct": e(
    "Take profit at (%)",
    "When the price is this far above what you paid, part of the position is sold to lock in gains.",
    "20, 40 and 60 percent for the three steps.",
    "Type a percentage for each step. Step 1 must still beat the trading fees."
  ),
  "exits.tranches.sellPct": e(
    "Sell this share of the position (%)",
    "How much of the original position is sold at that step. The rest keeps running. Whatever is left after the last step rides on the trailing stop.",
    "40, 30 and 20 percent, leaving 10 percent to ride.",
    "Type a percentage per step. The steps together must not add up to more than 100."
  ),
  "exits.trailingStopPct": e(
    "Trailing stop (%)",
    "After the last profit step, the final part follows the price up. If the price falls this far from its highest point, it is sold.",
    "10 percent.",
    "Type a percentage. Smaller locks in gains sooner but sells on small dips."
  ),
  "exits.softStopPct": e(
    "Soft stop (%)",
    "First warning level for a losing trade. When the loss reaches this, the app waits a short time to see if the price recovers.",
    "-10 percent.",
    "Type a negative percentage. It must be above the hard stop."
  ),
  "exits.softStopRecoverySeconds": e(
    "Soft stop wait (seconds)",
    "How long the app waits after the soft stop is hit. If the price has not recovered by then, it sells.",
    "15 seconds.",
    "Type a number of seconds."
  ),
  "exits.hardStopPct": e(
    "Hard stop (%)",
    "The last line of defense. If the loss reaches this, the position is sold immediately with no waiting.",
    "-15 percent. Fees take about 4.5 percent per round trip, so tighter stops would trigger too often.",
    "Type a negative percentage. It must be at or below the soft stop."
  ),
  "exits.sellBelowAverageEntry": e(
    "Sell if price falls under entry after gains",
    "After some profit has been taken, if the price drops back under what you paid, the rest is sold so a winner never turns into a bigger loss.",
    "On.",
    "Switch on to protect winners."
  ),
  "exits.maxHoldSeconds": e(
    "Maximum hold time (seconds)",
    "Every position of the main lane is closed by this time, no matter what. Other lanes have their own longest hold. This keeps trades short and stops you from getting stuck.",
    "300 seconds (5 minutes).",
    "Type a number of seconds. Longer holds expose you to more risk."
  ),
  "exits.stallExit.fromSeconds": e(
    "Stall check starts (seconds)",
    "A coin that goes nowhere is usually about to fade. The stall check starts looking this many seconds after the buy.",
    "60 seconds.",
    "Type a number of seconds. It must be before the end time."
  ),
  "exits.stallExit.toSeconds": e(
    "Stall check ends (seconds)",
    "The stall check window ends at this many seconds after the buy. If the gain is still too small by then, everything is sold.",
    "90 seconds.",
    "Type a number of seconds."
  ),
  "exits.stallExit.minPct": e(
    "Stall minimum gain (%)",
    "The gain a position must show inside the stall window to be kept. Less than this counts as stalled.",
    "3 percent.",
    "Type a percentage."
  ),
  "exits.bleederExit.afterSeconds": e(
    "Slow bleed check starts (seconds)",
    "A position that has never really gone up and keeps sinking is a slow bleed. This check starts after this many seconds.",
    "120 seconds.",
    "Type a number of seconds."
  ),
  "exits.bleederExit.belowPct": e(
    "Slow bleed loss level (%)",
    "If the position is down more than this, and it never rose much, it is sold.",
    "-20 percent.",
    "Type a negative percentage."
  ),
  "exits.bleederExit.peakNeverAbovePct": e(
    "Slow bleed peak limit (%)",
    "The check only applies to positions whose best gain stayed under this level, so real winners that pulled back are handled by the other rules.",
    "20 percent.",
    "Type a percentage."
  ),
  "exits.volumeTaper.windowSeconds": e(
    "Volume check window (seconds)",
    "Buying activity is measured in slices of this length. Several shrinking slices in a row mean interest is fading.",
    "10 seconds.",
    "Type a number of seconds."
  ),
  "exits.volumeTaper.decliningWindows": e(
    "Shrinking slices in a row",
    "How many slices in a row must show less buying than the one before for the app to react.",
    "3.",
    "Type a whole number. Higher reacts later."
  ),
  "exits.volumeTaper.lastBelowBaselinePct": e(
    "Latest slice below normal (%)",
    "The most recent slice must also be below this percentage of the normal buying level before the app sells.",
    "50 percent.",
    "Type a percentage."
  ),
  "exits.volumeTaper.sellPct": e(
    "Share to sell on fading volume (%)",
    "How much of the position is sold when buying activity fades.",
    "50 percent.",
    "Type a percentage."
  ),
  "exits.momentumDeath.afterHoldSeconds": e(
    "Momentum check starts (seconds)",
    "After holding this long, the app checks whether people are still buying.",
    "90 seconds.",
    "Type a number of seconds."
  ),
  "exits.momentumDeath.lookbackSeconds": e(
    "Momentum look-back (seconds)",
    "How far back the app looks when counting recent buys.",
    "45 seconds.",
    "Type a number of seconds."
  ),
  "exits.momentumDeath.minBuysPerMinute": e(
    "Minimum buys per minute",
    "If fewer buys than this are happening, the coin is dead in the water and the whole position is sold.",
    "0.5 buys per minute.",
    "Type a number. Higher sells dead coins sooner."
  ),
  "exits.whaleSellPctOfCurve": e(
    "Big seller alarm (% of pool)",
    "A whale is a wallet with a very large holding. If one sells this share of the pool in one go, the app sells everything at once.",
    "3 percent.",
    "Type a percentage. Lower is more cautious."
  ),
  "exits.exitOnDevSell": e(
    "Sell if the creator sells",
    "If the creator of the coin sells any of their coins, the app sells the whole position right away. Creators selling is the most common sign of a rug pull.",
    "On.",
    "Leave it switched on."
  ),
  "exits.sellOnMigration": e(
    "Sell when the coin graduates",
    "When a coin fills its pool it moves to a new market (called migration), and prices get wild. The app sells before that point.",
    "On.",
    "Leave it switched on."
  ),
  "exits.exitLoopMs": e(
    "Exit check interval (ms)",
    "How often the app re-checks every open position, in thousandths of a second. 1000 means once per second.",
    "1000.",
    "Type a number of milliseconds. Lower checks more often but uses more of your free data allowance."
  ),
  "fees.modelPumpFunPctPerSide": e(
    "pump.fun fee per side (%)",
    "The fee the app assumes pump.fun takes on each buy and each sell. It is set on the cautious side so results are not too rosy.",
    "1.25 percent (0.95 to pump.fun and 0.30 to the coin's creator).",
    "Type a percentage. We will check it against the official docs before any live trading."
  ),
  "fees.pumpFunCreatorPctPerSide": e(
    "Creator share of the pump.fun fee (%)",
    "Part of the pump.fun fee above that is paid to the person who made the coin. You still pay it, so it is shown as its own line in Fees paid.",
    "0.30 percent.",
    "Type a percentage. It must not be more than the pump.fun fee above."
  ),
  "fees.jitoTipSol": e(
    "Jito tip per trade (SOL)",
    "An optional extra tip some traders pay so a trade lands first. The app does not use it today, but if you set a number it is charged on every trade, including failed ones.",
    "0 SOL. Trades go through PumpPortal, which lands them with the priority fee alone.",
    "Leave at 0 unless trades keep missing. Typical tips are 0.001 to 0.01 SOL."
  ),
  "fees.pumpPortalPctPerSide": e(
    "PumpPortal fee per side (%), Lightning rate",
    "The fee charged by the service that builds the trades, on each buy and each sell.",
    "1.0 percent, PumpPortal's Lightning rate (their hosted wallet). It is the higher of the two published rates, so results are not too rosy.",
    "Type a percentage. PumpPortal lists 0.5 percent for trades you sign yourself (Local) and 1 percent for its hosted wallet (Lightning). We use 1 until a live path is chosen; the Strategy Lab also shows each lane at 0.5."
  ),
  "fees.priorityMicroLamports": e(
    "Priority fee rate",
    "A small tip paid to the network so a trade is processed quickly. This is the rate for that tip.",
    "150000.",
    "Leave it unless trades are being missed. Higher costs more."
  ),
  "fees.computeUnits": e(
    "Compute budget",
    "How much work a trade is allowed to use on the network. It sets the size of the priority fee.",
    "150000.",
    "Leave it as it is unless you know why you are changing it."
  ),
  "fees.pumpPortalPriorityFeeSol": e(
    "Priority fee per trade (SOL)",
    "The tip in SOL that is added to each trade through PumpPortal.",
    "0.0005 SOL.",
    "Type an amount of SOL. Keep it small, because it counts against profit."
  ),
  "fees.pumpPortalPriorityFeeCapSol": e(
    "Priority fee limit (SOL)",
    "If a sell fails, the app retries with a higher tip. This is the most it will ever tip.",
    "0.005 SOL.",
    "Type an amount of SOL."
  ),
  "paperFill.buyFailPct": e(
    "Pretend buys that fail (%)",
    "In real trading some buys do not go through. Paper mode makes this share of pretend buys fail so the results are not too good to be true.",
    "10 percent.",
    "Type a percentage. We will fine tune it from real trades later."
  ),
  "paperFill.sellFailPct": e(
    "Pretend sells that fail (%)",
    "The share of pretend sells that fail on the first try, like real ones sometimes do.",
    "15 percent.",
    "Type a percentage."
  ),
  "paperFill.delayMsMin": e(
    "Fastest fill delay (ms)",
    "Real trades take a moment. Pretend trades wait at least this long, in thousandths of a second, before filling.",
    "400.",
    "Type a number of milliseconds."
  ),
  "paperFill.delayMsMax": e(
    "Slowest fill delay (ms)",
    "Pretend trades wait no longer than this before filling. The delay is picked at random between the two numbers.",
    "1200.",
    "Type a number of milliseconds. It must be above the fastest delay."
  ),
  "paperFill.slippageCapPct": e(
    "Price slip limit (%)",
    "Slippage is the gap between the price you expected and the price you got. Pretend trades are filled with realistic slippage, up to this limit.",
    "15 percent.",
    "Type a percentage."
  ),
  "risk.maxPctBankrollPerTrade": e(
    "Trade size (% of bankroll)",
    "How much of your bankroll goes into one trade. Small bets mean one bad coin cannot hurt much.",
    "1 percent.",
    "Type a percentage. The result is then kept between the minimum and maximum trade size."
  ),
  "risk.minTradeSol": e(
    "Smallest trade (SOL)",
    "No trade is smaller than this, because very small trades lose too much to fixed costs.",
    "0.1 SOL.",
    "Type an amount of SOL."
  ),
  "risk.maxTradeSol": e(
    "Largest trade (SOL)",
    "No trade is bigger than this, even if the bankroll grows.",
    "0.25 SOL.",
    "Type an amount of SOL."
  ),
  "risk.maxOpenPositions": e(
    "Max open positions",
    "How many coins can be held at the same time.",
    "5.",
    "Type a whole number. Fewer is safer."
  ),
  "risk.maxTotalExposurePct": e(
    "Max total exposure (%)",
    "The total share of your bankroll that may be in open trades at once.",
    "5 percent.",
    "Type a percentage."
  ),
  "risk.dailyLossLimitPct": e(
    "Daily loss limit (%)",
    "If you lose this share of your bankroll in one day, the app stops trading until you restart it. The switch next to it turns this stop on or off. Kill switch, stops, size caps and open-position limits stay either way.",
    "7.5 percent.",
    "Type a percentage. Lower stops sooner. Use the switch in Settings to turn the stop off."
  ),
  "risk.dailyLossLimitEnabled": e(
    "Daily loss limit: On",
    "Turns the daily loss stop on or off for all lanes. Off: a bad day no longer halts trading by itself. The kill switch, per-trade stops, trade size caps, the open-position limit and each lane's losing streak stop still work.",
    "On. Paper only: losses are pretend, so off is fine for learning. In live mode, off needs a confirmation.",
    "Use the switch next to Daily loss limit in Settings."
  ),
  "risk.consecutiveLossStop": e(
    "Stop after losses in a row",
    "If this many trades in a row end in a stop-loss, the app pauses so a bad streak cannot snowball.",
    "3.",
    "Type a whole number."
  ),
  "risk.reduceSizeAfterWins": e(
    "Halve size after wins in a row",
    "After this many wins in a row, the next trade is half size. Winning streaks end, and this protects the gains.",
    "3.",
    "Type a whole number."
  ),
  "risk.cooldownSecondsPerToken": e(
    "Cooldown per coin (seconds)",
    "After trading a coin, the app will not trade it again for this long.",
    "300 seconds.",
    "Type a number of seconds."
  ),
  "learning.enabled": e(
    "Learning journal on",
    "When on, the app writes a note after every closed trade and, every so often, looks for patterns in the trades it has made.",
    "On. It only reads the app's own trade records and never touches Scam Shield, trade size or loss limits.",
    "Leave it on. Turning it off stops notes and reviews."
  ),
  "learning.reviewEveryTrades": e(
    "Review every (trades)",
    "After this many closed trades the app groups them (for example by how much SOL was in the curve) and looks for a group that did clearly better or worse.",
    "30. Fewer trades means the patterns are mostly luck.",
    "Type a whole number. Higher is more careful."
  ),
  "learning.shadowTrades": e(
    "Test a change for (trades)",
    "A proposed change is first tried in a separate pretend lane next to the normal one. It is used only if its trades show an average profit and the low end of the 95% range is above zero (at least 20 trades).",
    "30.",
    "Type a whole number. Higher is more careful."
  ),
  "learning.minSample": e(
    "Smallest group to trust (trades)",
    "A pattern is only reported if the group has at least this many trades. Small groups show patterns that are just luck.",
    "10. The app will not accept a number below 10.",
    "Type a whole number of 10 or more."
  ),
  "learning.minWinRateGapPts": e(
    "Gap needed (win rate points)",
    "A group must win this many percentage points more or less often than the other trades before it counts as a pattern.",
    "25. The app will not accept a number below 20.",
    "Type a number of 20 or more."
  ),
  "xMonitor.weights.kol": e(
    "X weight: smart followers (KOLs)",
    "How many points (out of the weights' total) a coin earns for being followed by crypto KOLs that the spare X account follows. It is the strongest sign of a real community. This is a starting guess from research, not a tested value.",
    "30. Needs the spare account to follow a few hundred KOLs.",
    "Type a number of 0 or more. The seven weights are rescaled to a 0 to 100 score, so only their proportions matter."
  ),
  "xMonitor.weights.engagement": e(
    "X weight: engagement quality",
    "Likes, replies and reposts per view (or per follower). About 1 to 5 percent is healthy. Much lower means a dead audience. A huge rate on a tiny account looks fake. This is a starting guess from research, not a tested value.",
    "20.",
    "Type a number of 0 or more."
  ),
  "xMonitor.weights.replies": e(
    "X weight: reply authenticity",
    "How many of the replies to the linked post look real. Repeated, generic, emoji-only replies and brand-new accounts count against it. This is a starting guess from research, not a tested value.",
    "10. Only works when the coin links a post.",
    "Type a number of 0 or more."
  ),
  "xMonitor.weights.growth": e(
    "X weight: organic follower growth",
    "Whether followers grew in step with engagement. A fast jump with no engagement scores zero. The app keeps follower counts per account in its database. This is a starting guess from research, not a tested value.",
    "10.",
    "Type a number of 0 or more."
  ),
  "xMonitor.weights.integrity": e(
    "X weight: account and handle integrity",
    "Account age, no sign of a rename, and an account that never belonged to an earlier coin. Also whether the handle matches the name or the coin. This is a starting guess from research, not a tested value.",
    "10.",
    "Type a number of 0 or more."
  ),
  "xMonitor.weights.community": e(
    "X weight: X Community presence",
    "A real X Community with at least 100 members and recent posts. A big community with almost no posts looks fake. This is a starting guess from research, not a tested value.",
    "10. No community scores zero, never negative.",
    "Type a number of 0 or more."
  ),
  "xMonitor.weights.narrative": e(
    "X weight: narrative strength",
    "How far the source post's author reaches and how old the account is, lowered if this coin is a late copy of the same post. This is a starting guess from research, not a tested value.",
    "10.",
    "Type a number of 0 or more."
  ),
  "xMonitor.pointsFactor": e(
    "Points per community point",
    "The token score gets round(community score times this) points. 0.15 means a perfect 100 adds 15.",
    "0.15. The app refuses anything above 0.15.",
    "Lower it to trust X less. It cannot be raised above 0.15."
  ),
  "xMonitor.maxPoints": e(
    "Most points X can add",
    "The ceiling on what X can add to the token score.",
    "15. The app refuses anything above 15, so X alone can never buy a coin.",
    "Lower it to trust X less."
  ),
  "xMonitor.blockBotReplyPct": e(
    "Block at this share of bot replies (%)",
    "If this share of the sampled replies looks like bots, the coin is blocked. This is a starting guess from research, not a tested value.",
    "30 percent.",
    "Type a percentage. Lower is stricter."
  ),
  "xMonitor.minReplySample": e(
    "Smallest reply sample",
    "Fewer replies than this are too few to judge, so they never block a coin and earn no points.",
    "8.",
    "Type a whole number."
  ),
  "xMonitor.maxCloneRank": e(
    "Latest allowed copy rank",
    "Many coins copy the same X post or community. Only the first few are worth anything. A coin later than this place is blocked. This is a starting guess from research, not a tested value.",
    "5.",
    "Type a whole number. Lower is stricter."
  ),
  "xMonitor.maxClones": e(
    "Most copies allowed",
    "If more coins than this link the same post or community, every one of them is blocked as a copy farm.",
    "10.",
    "Type a whole number."
  ),
  "xMonitor.cloneWindowHours": e(
    "Same story window (hours)",
    "Coins linking the same post or community within this time count as copies of each other.",
    "24.",
    "Type a whole number of hours."
  ),
  "xMonitor.bigAccountFollowers": e(
    "Big account (followers)",
    "A post by an account this big must mention the coin's name, ticker or address, or the coin is blocked. Borrowing a famous post is a common trick. This is a starting guess from research, not a tested value.",
    "50,000.",
    "Type a number of followers."
  ),
  "xMonitor.topTierFollowers": e(
    "Top-tier KOL (followers)",
    "One smart follower this big counts as full marks for the smart follower part.",
    "200,000.",
    "Type a number of followers."
  ),
  "xMonitor.trendMinCoins": e(
    "Coins that make a narrative",
    "Several coins launched from the same post, community or account within the window make a trending narrative in Thesis Finder.",
    "3.",
    "Type a whole number."
  ),
  "xMonitor.trendWindowMinutes": e(
    "Narrative window (minutes)",
    "How far back Thesis Finder looks for launches from the same story.",
    "60.",
    "Type a number of minutes."
  ),
  "xMonitor.maxAgeMinutes": e(
    "Oldest X data used (minutes)",
    "X data older than this is stale. It counts as unknown, never as a pass: no points and no block.",
    "30.",
    "Type a number of minutes."
  ),
  "xMonitor.jobWaitSecs": e(
    "Drop a waiting page after (seconds)",
    "A page the extension has not started by now is dropped as stale, because the coin has moved on.",
    "120.",
    "Type a number of seconds."
  ),
  "xMonitor.blockWhenNoXLink": e(
    "Block coins with no X link",
    "When on, a coin with no usable X link is blocked while X Monitor is working. When off, it just gets no X points.",
    "Off. Many real coins only have a website or Telegram.",
    "Switch on to be stricter."
  ),
  "xMonitor.pacing.minGapSecs": e(
    "Default shortest wait (seconds)",
    "Starting value for the shortest wait between pages. You can change the live value in this section.",
    "8.",
    "Use the pacing boxes above."
  ),
  "xMonitor.pacing.maxGapSecs": e(
    "Default longest wait (seconds)",
    "Starting value for the longest wait between pages.",
    "15.",
    "Use the pacing boxes above."
  ),
  "xMonitor.pacing.maxLoadsPerHour": e(
    "Default pages per hour",
    "Starting value for the hourly page limit.",
    "120.",
    "Use the pacing boxes above."
  ),
  "xMonitor.pacing.cacheMinutes": e(
    "Default cache time (minutes)",
    "Starting value for how long a page's data is kept before it is read again.",
    "30.",
    "Use the pacing boxes above."
  ),
  "risk.liveMinSolReserve": e(
    "Keep in wallet (SOL)",
    "Live mode only. This much SOL is always left in the wallet to pay network fees and cannot be traded.",
    "0.02 SOL.",
    "Type an amount of SOL."
  ),
  "strategies.gradConfirm.enabled": e("Graduation confirm: On", "Switches this paper lane on or off. Off means it never buys.", "on, until the Strategy Lab shows it losing.", "Use the switch in Settings, Strategy Lab, or set true or false in config.json."),
  "strategies.gradConfirm.style": e("Graduation confirm: Lane name", "The name this lane uses in the journal, the stats and the Obsidian tag.", "leave as it is.", "Fixed."),
  "strategies.gradConfirm.entryPct": e("Graduation confirm: Entry progress (%)", "Buy when the curve reaches this share of the graduation amount (real SOL divided by 85).", "55, from the research.", "Higher waits for more proof but leaves less room to the 90% target."),
  "strategies.gradConfirm.holdSecs": e("Graduation confirm: Hold time (s)", "Progress must stay at or above the entry level this long before buying.", "60.", "Longer filters out quick spikes but buys later."),
  "strategies.gradConfirm.abandonDropPts": e("Graduation confirm: Give-up drop (points)", "During the hold, stop watching if progress falls this many points below the entry level.", "20.", "Smaller gives up sooner."),
  "strategies.gradConfirm.abandonFloorPct": e("Graduation confirm: Give-up floor (%)", "During the hold, stop watching if progress falls below this level.", "30.", "Lower keeps watching weaker coins."),
  "strategies.gradConfirm.maxAbovePts": e("Graduation confirm: Highest entry above line (points)", "Do not buy if progress is already this far above the entry line.", "20.", "Smaller avoids buying near the top."),
  "strategies.gradConfirm.minAgeSecs": e("Graduation confirm: Youngest coin (s)", "The lane ignores coins younger than this.", "the default.", "Raise to skip the first seconds of a launch."),
  "strategies.gradConfirm.stopDropPts": e("Graduation confirm: Protective exit (points)", "Sell if progress falls this many points below where it bought.", "20.", "Smaller sells sooner on a fall."),
  "strategies.gradConfirm.maxHoldSeconds": e("Graduation confirm: Longest hold (s)", "Sell everything after this long. Graduation confirm holds up to 45 minutes on purpose, which breaks the 5 minute rule of the main lane.", "the default for each lane.", "Lower sells earlier."),
  "strategies.gradConfirm.maxOpen": e("Graduation confirm: Most open positions", "How many positions this lane may hold at once.", "3 to 5.", "Lower risks less at once."),
  "strategies.earlyCrowd.enabled": e("Early crowd: On", "Switches this paper lane on or off. Off means it never buys.", "on, until the Strategy Lab shows it losing.", "Use the switch in Settings, Strategy Lab, or set true or false in config.json."),
  "strategies.earlyCrowd.style": e("Early crowd: Lane name", "The name this lane uses in the journal, the stats and the Obsidian tag.", "leave as it is.", "Fixed."),
  "strategies.earlyCrowd.decisionSecs": e("Early crowd: Decision age (s)", "The lane decides once, when the coin is this old.", "300 (5 minutes).", "Fixed by the research rule."),
  "strategies.earlyCrowd.minTraders": e("Early crowd: Fewest traders", "Unique traders needed in the first 5 minutes.", "21.", "Higher asks for a bigger crowd."),
  "strategies.earlyCrowd.maxBlock0Wallets": e("Early crowd: Creation block wallets (under)", "Fewer than this many other wallets may buy in the creation block, or it looks like a bundle.", "20.", "Lower is stricter."),
  "strategies.earlyCrowd.maxBlock0SupplyPct": e("Early crowd: Creation block supply (under %)", "Less than this share of the supply may be bought in the creation block.", "50.", "Lower is stricter."),
  "strategies.earlyCrowd.telegramBonusTraders": e("Early crowd: Telegram bonus (traders)", "A Telegram link counts as this many extra traders.", "3.", "0 turns the bonus off."),
  "strategies.earlyCrowd.maxDropFromPeakPct": e("Early crowd: Furthest below peak (%)", "Do not buy if the price is already this far below its peak.", "40.", "Lower is stricter."),
  "strategies.earlyCrowd.ladder.atPct": e("Early crowd: Ladder step gain (%)", "When the gain reaches this, the trailing stop of this step starts.", "+50 then +100.", "Change in config.json."),
  "strategies.earlyCrowd.ladder.trailPct": e("Early crowd: Trailing stop (%)", "Sell when the price falls this far from its best price since the step started.", "10 or 15.", "Smaller sells sooner and keeps less."),
  "strategies.earlyCrowd.stopPct": e("Early crowd: Stop loss (%)", "Sell everything when the position is this far down.", "the default for each lane.", "Closer to 0 loses less per trade but stops out more often."),
  "strategies.earlyCrowd.maxHoldSeconds": e("Early crowd: Longest hold (s)", "Sell everything after this long. Graduation confirm holds up to 45 minutes on purpose, which breaks the 5 minute rule of the main lane.", "the default for each lane.", "Lower sells earlier."),
  "strategies.earlyCrowd.maxOpen": e("Early crowd: Most open positions", "How many positions this lane may hold at once.", "3 to 5.", "Lower risks less at once."),
  "strategies.breakout.enabled": e("Breakout: On", "Switches this paper lane on or off. Off means it never buys.", "on, until the Strategy Lab shows it losing.", "Use the switch in Settings, Strategy Lab, or set true or false in config.json."),
  "strategies.breakout.style": e("Breakout: Lane name", "The name this lane uses in the journal, the stats and the Obsidian tag.", "leave as it is.", "Fixed."),
  "strategies.breakout.minRealSol": e("Breakout: Fewest SOL in the curve", "Real SOL the curve must hold before a breakout counts.", "20.", "Higher waits for bigger coins."),
  "strategies.breakout.breakoutPct": e("Breakout: Breakout size (%)", "The price must be this far above its recent high.", "2.", "Higher needs a stronger break."),
  "strategies.breakout.lookbackSlots": e("Breakout: Recent high window (slots)", "How many slots (about 0.4 s each) the recent high covers.", "60, about 24 s.", "Longer looks for bigger breaks."),
  "strategies.breakout.lookbackSecsFallback": e("Breakout: Recent high window (s)", "The same window in seconds, used when slots are missing.", "24.", "Keep it equal to the slots times 0.4."),
  "strategies.breakout.minAgeSecs": e("Breakout: Youngest coin (s)", "The lane ignores coins younger than this.", "the default.", "Raise to skip the first seconds of a launch."),
  "strategies.breakout.trailPct": e("Breakout: Trailing stop (%)", "Sell when the price falls this far from its best price since the step started.", "10 or 15.", "Smaller sells sooner and keeps less."),
  "strategies.breakout.stopPct": e("Breakout: Stop loss (%)", "Sell everything when the position is this far down.", "the default for each lane.", "Closer to 0 loses less per trade but stops out more often."),
  "strategies.breakout.maxHoldSeconds": e("Breakout: Longest hold (s)", "Sell everything after this long. Graduation confirm holds up to 45 minutes on purpose, which breaks the 5 minute rule of the main lane.", "the default for each lane.", "Lower sells earlier."),
  "strategies.breakout.maxOpen": e("Breakout: Most open positions", "How many positions this lane may hold at once.", "3 to 5.", "Lower risks less at once."),
  "strategies.secondWave.enabled": e("Second wave: On", "Switches this paper lane on or off. Off means it never buys.", "on, until the Strategy Lab shows it losing.", "Use the switch in Settings, Strategy Lab, or set true or false in config.json."),
  "strategies.secondWave.style": e("Second wave: Lane name", "The name this lane uses in the journal, the stats and the Obsidian tag.", "leave as it is.", "Fixed."),
  "strategies.secondWave.minRunMultiple": e("Second wave: Fewest times launch price", "The coin must first reach this many times its launch price.", "2.", "Higher waits for bigger first runs."),
  "strategies.secondWave.givebackPct": e("Second wave: Give-back (%)", "After the run, the price must fall more than this share from its peak.", "50.", "Higher waits for a deeper fall."),
  "strategies.secondWave.flowWindowSecs": e("Second wave: Buy flow window (s)", "The window used to measure buying coming back.", "30.", "Shorter reacts faster but is noisier."),
  "strategies.secondWave.minNetFlowSol": e("Second wave: Net buy flow (SOL)", "Buys minus sells in the window must be above this.", "1.", "Higher asks for stronger buying."),
  "strategies.secondWave.minBuyers": e("Second wave: Fewest distinct buyers", "Different wallets that must buy in the window.", "5.", "Higher is stricter."),
  "strategies.secondWave.minAgeSecs": e("Second wave: Youngest coin (s)", "The lane ignores coins younger than this.", "the default.", "Raise to skip the first seconds of a launch."),
  "strategies.secondWave.tp1Pct": e("Second wave: First sale at gain (%)", "Sell part of the position at this gain.", "50.", "Lower takes profit sooner."),
  "strategies.secondWave.tp1SellPct": e("Second wave: First sale size (%)", "The share of the position sold at the first sale.", "50.", "Higher locks in more."),
  "strategies.secondWave.trailPct": e("Second wave: Trailing stop (%)", "Sell when the price falls this far from its best price since the step started.", "10 or 15.", "Smaller sells sooner and keeps less."),
  "strategies.secondWave.stopPct": e("Second wave: Stop loss (%)", "Sell everything when the position is this far down.", "the default for each lane.", "Closer to 0 loses less per trade but stops out more often."),
  "strategies.secondWave.maxHoldSeconds": e("Second wave: Longest hold (s)", "Sell everything after this long. Graduation confirm holds up to 45 minutes on purpose, which breaks the 5 minute rule of the main lane.", "the default for each lane.", "Lower sells earlier."),
  "strategies.secondWave.maxOpen": e("Second wave: Most open positions", "How many positions this lane may hold at once.", "3 to 5.", "Lower risks less at once."),
  "strategies.sweepReclaim.enabled": e("Sweep and reclaim: On", "Switches this paper lane on or off. Off means it never buys. Adapted from the forex and futures \"liquidity sweep\" idea of the TJR Trades educator. No proven edge on bonding curves.", "on, until the Strategy Lab shows it losing.", "Use the switch in Settings, Strategy Lab, or set true or false in config.json."),
  "strategies.sweepReclaim.style": e("Sweep and reclaim: Lane name", "The name this lane uses in the journal, the stats and the Obsidian tag. Adapted from the forex and futures \"liquidity sweep\" idea of the TJR Trades educator. No proven edge on bonding curves.", "leave as it is.", "Fixed."),
  "strategies.sweepReclaim.candleSecs": e("Sweep and reclaim: Candle length (s)", "How many seconds one candle covers.", "5, 15 or 60 as shipped.", "Longer smooths noise but reacts later."),
  "strategies.sweepReclaim.swingLookback": e("Sweep and reclaim: Swing low window (candles)", "The swing low is the lowest low of this many candles.", "12.", "Longer looks further back."),
  "strategies.sweepReclaim.minSweepPct": e("Sweep and reclaim: Sweep depth (%)", "A candle low must break the swing low by at least this much.", "0.5.", "Higher needs a deeper sweep."),
  "strategies.sweepReclaim.reclaimWithin": e("Sweep and reclaim: Reclaim window (candles)", "Price must close back above the swing low within this many candles.", "3.", "Longer is looser."),
  "strategies.sweepReclaim.minFlowRatio": e("Sweep and reclaim: Buy over sell volume", "Buy SOL in the reclaim candles must be at least this many times sell SOL.", "2.", "Higher is stricter."),
  "strategies.sweepReclaim.minBuyers": e("Sweep and reclaim: Fewest distinct buyers", "Different wallets that must buy.", "as shipped.", "Higher is stricter."),
  "strategies.sweepReclaim.curveRisingSecs": e("Sweep and reclaim: Curve SOL look-back (s)", "Curve SOL must be higher than it was this many seconds earlier.", "60.", "Longer asks for a longer rise."),
  "strategies.sweepReclaim.stopBufferPct": e("Sweep and reclaim: Stop buffer (%)", "How far under the structure low the stop sits.", "0.5.", "Larger gives the price more room."),
  "strategies.sweepReclaim.targetR": e("Sweep and reclaim: Target (times R)", "The target in multiples of R, the distance from entry to stop.", "2.", "Higher aims further and hits less often."),
  "strategies.sweepReclaim.maxStopPct": e("Sweep and reclaim: Widest stop (%)", "Skip a setup whose stop is further than this below the entry.", "15 or 25 as shipped.", "Lower skips more setups."),
  "strategies.sweepReclaim.minAgeSecs": e("Sweep and reclaim: Youngest coin (s)", "The lane ignores coins younger than this.", "60.", "Raise to skip the first seconds of a launch."),
  "strategies.sweepReclaim.sizeSol": e("Sweep and reclaim: Trade size (SOL)", "The fixed size of every trade in this lane.", "0.1.", "Fixed so lanes compare fairly."),
  "strategies.sweepReclaim.maxHoldSeconds": e("Sweep and reclaim: Longest hold (s)", "Sell everything after this long.", "as shipped.", "Lower sells earlier."),
  "strategies.sweepReclaim.maxOpen": e("Sweep and reclaim: Most open positions", "How many positions this lane may hold at once.", "3 (2 for quick scalp, a concentration test).", "Lower risks less at once."),
  "strategies.bosFvg.enabled": e("Break and gap: On", "Switches this paper lane on or off. Off means it never buys. Adapted from the forex and futures \"break of structure and fair value gap\" idea of the TJR Trades educator. No proven edge on bonding curves.", "on, until the Strategy Lab shows it losing.", "Use the switch in Settings, Strategy Lab, or set true or false in config.json."),
  "strategies.bosFvg.style": e("Break and gap: Lane name", "The name this lane uses in the journal, the stats and the Obsidian tag. Adapted from the forex and futures \"break of structure and fair value gap\" idea of the TJR Trades educator. No proven edge on bonding curves.", "leave as it is.", "Fixed."),
  "strategies.bosFvg.candleSecs": e("Break and gap: Candle length (s)", "How many seconds one candle covers.", "5, 15 or 60 as shipped.", "Longer smooths noise but reacts later."),
  "strategies.bosFvg.bosLookback": e("Break and gap: Break of structure window (candles)", "A close above the high of this many earlier candles counts as a break of structure.", "8.", "Longer needs a bigger break."),
  "strategies.bosFvg.minBodyMult": e("Break and gap: Gap candle body (times average)", "The middle candle of the gap needs a body this many times the average body.", "2.", "Higher needs a stronger move."),
  "strategies.bosFvg.entryWindowSecs": e("Break and gap: Pullback time (s)", "Price must come back to the gap middle within this long.", "180 (3 minutes).", "Longer waits more."),
  "strategies.bosFvg.stopBufferPct": e("Break and gap: Stop buffer (%)", "How far under the structure low the stop sits.", "0.5.", "Larger gives the price more room."),
  "strategies.bosFvg.halfAtR": e("Break and gap: Half sold at (times R)", "Half of the position is sold at this many R.", "2.", "Higher waits longer."),
  "strategies.bosFvg.halfSellPct": e("Break and gap: Half sale size (%)", "The share sold at the first target.", "50.", "Higher locks in more."),
  "strategies.bosFvg.finalR": e("Break and gap: Final target (times R)", "The rest is sold at this many R, or earlier if the price falls under the last swing low.", "3.", "Higher aims further."),
  "strategies.bosFvg.trailCandles": e("Break and gap: Swing low window after the half (candles)", "After the half is sold the stop trails under the lowest low of this many finished candles.", "4.", "Longer trails looser."),
  "strategies.bosFvg.maxStopPct": e("Break and gap: Widest stop (%)", "Skip a setup whose stop is further than this below the entry.", "15 or 25 as shipped.", "Lower skips more setups."),
  "strategies.bosFvg.minAgeSecs": e("Break and gap: Youngest coin (s)", "The lane ignores coins younger than this.", "60.", "Raise to skip the first seconds of a launch."),
  "strategies.bosFvg.sizeSol": e("Break and gap: Trade size (SOL)", "The fixed size of every trade in this lane.", "0.1.", "Fixed so lanes compare fairly."),
  "strategies.bosFvg.maxHoldSeconds": e("Break and gap: Longest hold (s)", "Sell everything after this long.", "as shipped.", "Lower sells earlier."),
  "strategies.bosFvg.maxOpen": e("Break and gap: Most open positions", "How many positions this lane may hold at once.", "3 (2 for quick scalp, a concentration test).", "Lower risks less at once."),
  "strategies.proofMomentum.enabled": e("Momentum after proof: On", "Switches this paper lane on or off. Off means it never buys. A generic heuristic. The research on the streamer it was first filed under found no actual rules from him, so this is not his method.", "on, until the Strategy Lab shows it losing.", "Use the switch in Settings, Strategy Lab, or set true or false in config.json."),
  "strategies.proofMomentum.style": e("Momentum after proof: Lane name", "The name this lane uses in the journal, the stats and the Obsidian tag. A generic heuristic. The research on the streamer it was first filed under found no actual rules from him, so this is not his method.", "leave as it is.", "Fixed."),
  "strategies.proofMomentum.minProgressPct": e("Momentum after proof: Lowest curve progress (%)", "Real SOL divided by 85, as a percent.", "as shipped.", "Higher waits for a bigger coin."),
  "strategies.proofMomentum.maxProgressPct": e("Momentum after proof: Highest curve progress (%)", "The lane does not buy above this progress.", "as shipped.", "Lower buys earlier."),
  "strategies.proofMomentum.minBuyers": e("Momentum after proof: Fewest distinct buyers", "Different wallets that must buy.", "as shipped.", "Higher is stricter."),
  "strategies.proofMomentum.minBuySellRatio": e("Momentum after proof: Buys over sells", "Buy count divided by sell count in the window must be at least this.", "as shipped.", "Higher is stricter."),
  "strategies.proofMomentum.ratioWindowSecs": e("Momentum after proof: Ratio window (s)", "The window the buy and sell counts cover.", "300 or 60 as shipped.", "Shorter reacts faster but is noisier."),
  "strategies.proofMomentum.maxCreatorPct": e("Momentum after proof: Creator holding (max %)", "The creator may hold at most this share of the supply.", "5 or 10 as shipped.", "Lower is stricter."),
  "strategies.proofMomentum.tp1Pct": e("Momentum after proof: First sale at gain (%)", "Sell part of the position at this gain.", "100.", "Lower takes profit sooner."),
  "strategies.proofMomentum.tp1SellPct": e("Momentum after proof: First sale size (%)", "The share of the position sold at the first sale.", "50.", "Higher locks in more."),
  "strategies.proofMomentum.trailPct": e("Momentum after proof: Trailing stop (%)", "Sell the rest when the price falls this far from its best price.", "25 or 30 as shipped.", "Smaller sells sooner and keeps less."),
  "strategies.proofMomentum.stopPct": e("Momentum after proof: Stop loss (%)", "Sell everything when the position is this far down.", "-30 (-15 for quick scalp).", "Closer to 0 loses less per trade but stops out more often."),
  "strategies.proofMomentum.timeStopSecs": e("Momentum after proof: Time stop (s)", "When the position is this old and still under the minimum gain, it is closed.", "as shipped.", "Shorter gives up sooner."),
  "strategies.proofMomentum.timeStopMinPct": e("Momentum after proof: Time stop gain (%)", "The gain the position needs at the time stop to stay open.", "as shipped.", "Higher closes more."),
  "strategies.proofMomentum.sizeSol": e("Momentum after proof: Trade size (SOL)", "The fixed size of every trade in this lane.", "0.1.", "Fixed so lanes compare fairly."),
  "strategies.proofMomentum.maxHoldSeconds": e("Momentum after proof: Longest hold (s)", "Sell everything after this long.", "as shipped.", "Lower sells earlier."),
  "strategies.proofMomentum.maxOpen": e("Momentum after proof: Most open positions", "How many positions this lane may hold at once.", "3 (2 for quick scalp, a concentration test).", "Lower risks less at once."),
  "strategies.dipReclaim.enabled": e("Dip reclaim: On", "Switches this paper lane on or off. Off means it never buys. A generic heuristic. Not any named trader's method.", "on, until the Strategy Lab shows it losing.", "Use the switch in Settings, Strategy Lab, or set true or false in config.json."),
  "strategies.dipReclaim.style": e("Dip reclaim: Lane name", "The name this lane uses in the journal, the stats and the Obsidian tag. A generic heuristic. Not any named trader's method.", "leave as it is.", "Fixed."),
  "strategies.dipReclaim.minPeakProgressPct": e("Dip reclaim: Peak progress needed (%)", "The coin must have reached this progress before the pullback.", "70.", "Higher needs a bigger run."),
  "strategies.dipReclaim.minPullbackPct": e("Dip reclaim: Smallest pullback (%)", "The price must have fallen at least this far from its peak.", "20.", "Higher waits for a deeper dip."),
  "strategies.dipReclaim.maxPullbackPct": e("Dip reclaim: Largest pullback (%)", "A deeper fall than this is treated as a dead coin.", "35.", "Lower skips more."),
  "strategies.dipReclaim.candleSecs": e("Dip reclaim: Candle length (s)", "How many seconds one candle covers.", "5, 15 or 60 as shipped.", "Longer smooths noise but reacts later."),
  "strategies.dipReclaim.minBuySellRatio": e("Dip reclaim: Buys over sells", "Buy count divided by sell count in the window must be at least this.", "as shipped.", "Higher is stricter."),
  "strategies.dipReclaim.ratioWindowSecs": e("Dip reclaim: Ratio window (s)", "The window the buy and sell counts cover.", "300 or 60 as shipped.", "Shorter reacts faster but is noisier."),
  "strategies.dipReclaim.stopBufferPct": e("Dip reclaim: Stop buffer (%)", "How far under the structure low the stop sits.", "0.5.", "Larger gives the price more room."),
  "strategies.dipReclaim.tp1Pct": e("Dip reclaim: First sale at gain (%)", "Sell part of the position at this gain.", "100.", "Lower takes profit sooner."),
  "strategies.dipReclaim.tp1SellPct": e("Dip reclaim: First sale size (%)", "The share of the position sold at the first sale.", "50.", "Higher locks in more."),
  "strategies.dipReclaim.trailPct": e("Dip reclaim: Trailing stop (%)", "Sell the rest when the price falls this far from its best price.", "25 or 30 as shipped.", "Smaller sells sooner and keeps less."),
  "strategies.dipReclaim.stopPct": e("Dip reclaim: Stop loss (%)", "Sell everything when the position is this far down.", "-30 (-15 for quick scalp).", "Closer to 0 loses less per trade but stops out more often."),
  "strategies.dipReclaim.timeStopSecs": e("Dip reclaim: Time stop (s)", "When the position is this old and still under the minimum gain, it is closed.", "as shipped.", "Shorter gives up sooner."),
  "strategies.dipReclaim.timeStopMinPct": e("Dip reclaim: Time stop gain (%)", "The gain the position needs at the time stop to stay open.", "as shipped.", "Higher closes more."),
  "strategies.dipReclaim.sizeSol": e("Dip reclaim: Trade size (SOL)", "The fixed size of every trade in this lane.", "0.1.", "Fixed so lanes compare fairly."),
  "strategies.dipReclaim.maxHoldSeconds": e("Dip reclaim: Longest hold (s)", "Sell everything after this long.", "as shipped.", "Lower sells earlier."),
  "strategies.dipReclaim.maxOpen": e("Dip reclaim: Most open positions", "How many positions this lane may hold at once.", "3 (2 for quick scalp, a concentration test).", "Lower risks less at once."),
  "strategies.attentionEarly.enabled": e("Attention early: On", "Switches this paper lane on or off. Off means it never buys. Inspired by what the trader Orangie says in public about being early on coins people talk about. He published no exact rules; every number is our guess.", "on, until the Strategy Lab shows it losing.", "Use the switch in Settings, Strategy Lab, or set true or false in config.json."),
  "strategies.attentionEarly.style": e("Attention early: Lane name", "The name this lane uses in the journal, the stats and the Obsidian tag. Inspired by what the trader Orangie says in public about being early on coins people talk about. He published no exact rules; every number is our guess.", "leave as it is.", "Fixed."),
  "strategies.attentionEarly.minProgressPct": e("Attention early: Lowest curve progress (%)", "Real SOL divided by 85, as a percent.", "as shipped.", "Higher waits for a bigger coin."),
  "strategies.attentionEarly.maxProgressPct": e("Attention early: Highest curve progress (%)", "The lane does not buy above this progress.", "as shipped.", "Lower buys earlier."),
  "strategies.attentionEarly.minBuyers": e("Attention early: Fewest distinct buyers", "Different wallets that must buy.", "as shipped.", "Higher is stricter."),
  "strategies.attentionEarly.windowSecs": e("Attention early: Window (s)", "The window the buyer count and the ratio cover.", "60.", "Shorter reacts faster but is noisier."),
  "strategies.attentionEarly.minBuySellRatio": e("Attention early: Buys over sells", "Buy count divided by sell count in the window must be at least this.", "as shipped.", "Higher is stricter."),
  "strategies.attentionEarly.tp1Pct": e("Attention early: First sale at gain (%)", "Sell part of the position at this gain.", "100.", "Lower takes profit sooner."),
  "strategies.attentionEarly.tp1SellPct": e("Attention early: First sale size (%)", "The share of the position sold at the first sale.", "50.", "Higher locks in more."),
  "strategies.attentionEarly.trailPct": e("Attention early: Trailing stop (%)", "Sell the rest when the price falls this far from its best price.", "25 or 30 as shipped.", "Smaller sells sooner and keeps less."),
  "strategies.attentionEarly.stopPct": e("Attention early: Stop loss (%)", "Sell everything when the position is this far down.", "-30 (-15 for quick scalp).", "Closer to 0 loses less per trade but stops out more often."),
  "strategies.attentionEarly.timeStopSecs": e("Attention early: Time stop (s)", "When the position is this old and still under the minimum gain, it is closed.", "as shipped.", "Shorter gives up sooner."),
  "strategies.attentionEarly.timeStopMinPct": e("Attention early: Time stop gain (%)", "The gain the position needs at the time stop to stay open.", "as shipped.", "Higher closes more."),
  "strategies.attentionEarly.sizeSol": e("Attention early: Trade size (SOL)", "The fixed size of every trade in this lane.", "0.1.", "Fixed so lanes compare fairly."),
  "strategies.attentionEarly.maxHoldSeconds": e("Attention early: Longest hold (s)", "Sell everything after this long.", "as shipped.", "Lower sells earlier."),
  "strategies.attentionEarly.maxOpen": e("Attention early: Most open positions", "How many positions this lane may hold at once.", "3 (2 for quick scalp, a concentration test).", "Lower risks less at once."),
  "strategies.attentionEarlyClean.enabled": e("Attention early, clean: On", "Switches this paper lane on or off. Off means it never buys. Attention early plus clean-launch filters, run beside it to measure what the filters add. Every number is our guess.", "on, until the Strategy Lab shows it losing.", "Use the switch in Settings, Strategy Lab, or set true or false in config.json."),
  "strategies.attentionEarlyClean.style": e("Attention early, clean: Lane name", "The name this lane uses in the journal, the stats and the Obsidian tag. Attention early plus clean-launch filters, run beside it to measure what the filters add. Every number is our guess.", "leave as it is.", "Fixed."),
  "strategies.attentionEarlyClean.maxCreatorPct": e("Attention early, clean: Creator holding (max %)", "The creator may hold at most this share of the supply.", "5 or 10 as shipped.", "Lower is stricter."),
  "strategies.attentionEarlyClean.maxTopHolderPct": e("Attention early, clean: Biggest holder (max %)", "The biggest holder that is not the curve may hold at most this share. Unknown never passes.", "8.", "Lower is stricter."),
  "strategies.attentionEarlyClean.maxCreationSlotBuys": e("Attention early, clean: Creation slot buys (max)", "Buys by other wallets in the creation slot.", "3.", "Lower is stricter."),
  "strategies.attentionEarlyClean.sizeSol": e("Attention early, clean: Trade size (SOL)", "The fixed size of every trade in this lane.", "0.1.", "Fixed so lanes compare fairly."),
  "strategies.attentionEarlyClean.maxOpen": e("Attention early, clean: Most open positions", "How many positions this lane may hold at once.", "3 (2 for quick scalp, a concentration test).", "Lower risks less at once."),
  "strategies.quickScalp.enabled": e("Quick scalp: On", "Switches this paper lane on or off. Off means it never buys. Inspired by what the trader Insentos says in public about small quick profits. He published no exact rules; every number is our guess.", "on, until the Strategy Lab shows it losing.", "Use the switch in Settings, Strategy Lab, or set true or false in config.json."),
  "strategies.quickScalp.style": e("Quick scalp: Lane name", "The name this lane uses in the journal, the stats and the Obsidian tag. Inspired by what the trader Insentos says in public about small quick profits. He published no exact rules; every number is our guess.", "leave as it is.", "Fixed."),
  "strategies.quickScalp.maxProgressPct": e("Quick scalp: Highest curve progress (%)", "The lane does not buy above this progress.", "as shipped.", "Lower buys earlier."),
  "strategies.quickScalp.minBuyers": e("Quick scalp: Fewest distinct buyers", "Different wallets that must buy.", "as shipped.", "Higher is stricter."),
  "strategies.quickScalp.windowSecs": e("Quick scalp: Window (s)", "The window the buyer count and the ratio cover.", "60.", "Shorter reacts faster but is noisier."),
  "strategies.quickScalp.minBuySellRatio": e("Quick scalp: Buys over sells", "Buy count divided by sell count in the window must be at least this.", "as shipped.", "Higher is stricter."),
  "strategies.quickScalp.maxCreatorPct": e("Quick scalp: Creator holding (max %)", "The creator may hold at most this share of the supply.", "5 or 10 as shipped.", "Lower is stricter."),
  "strategies.quickScalp.tpPct": e("Quick scalp: Take profit (%)", "Sell everything at this gain.", "25.", "Lower takes profit sooner."),
  "strategies.quickScalp.stopPct": e("Quick scalp: Stop loss (%)", "Sell everything when the position is this far down.", "-30 (-15 for quick scalp).", "Closer to 0 loses less per trade but stops out more often."),
  "strategies.quickScalp.timeStopSecs": e("Quick scalp: Time stop (s)", "When the position is this old and still under the minimum gain, it is closed.", "as shipped.", "Shorter gives up sooner."),
  "strategies.quickScalp.timeStopMinPct": e("Quick scalp: Time stop gain (%)", "The gain the position needs at the time stop to stay open.", "as shipped.", "Higher closes more."),
  "strategies.quickScalp.sizeSol": e("Quick scalp: Trade size (SOL)", "The fixed size of every trade in this lane.", "0.1.", "Fixed so lanes compare fairly."),
  "strategies.quickScalp.maxHoldSeconds": e("Quick scalp: Longest hold (s)", "Sell everything after this long.", "as shipped.", "Lower sells earlier."),
  "strategies.quickScalp.maxOpen": e("Quick scalp: Most open positions", "How many positions this lane may hold at once.", "3 (2 for quick scalp, a concentration test).", "Lower risks less at once."),
  "strategies.maxCostPctOfR": e("Cost rule (% of R)", "Sweep and reclaim, break and gap, momentum after proof and dip reclaim skip a setup whose round-trip cost (fees both ways, fixed fees, rent, price impact) is more than this share of R, the distance to the stop. With today's fees the cost is about 8% of the price, so a lower number blocks most setups. 0 turns the rule off.", "60, so paper can measure these lanes.", "Lower it to be stricter."),
  "filters.washMinBuyers60s": e("Wash check: Buyers needed (60 s)", "The momentum lane skips a coin with fewer than this many different buyers in the last minute, a sign the volume is a few wallets trading with themselves. Learning mode can loosen it on paper while it collects data.", "15.", "Lower takes more trades."),
  "filters.washTop3SharePct": e("Wash check: Top 3 wallets max (%)", "Skips a coin when its 3 busiest wallets made more than this share of recent trades.", "40.", "Higher takes more trades."),
  "strategies.skipNearGraduation.enabled": e("Skip near graduation: On", "Experiment from the trader Insentos's idea that coins get too expensive near the top: momentum-type lanes (not graduation confirm, not the deep sprint) skip a coin already this far along the curve. Each skip is counted and logged.", "off until you want to test it.", "Turn on in config.json."),
  "strategies.skipNearGraduation.atProgressPct": e("Skip near graduation: Line (%)", "Curve progress at or above which the experiment skips a coin.", "85.", "Lower skips more."),
  "strategies.xBar.minSamples": e("X bar: Scores needed", "The attention lanes need an X score above the running median plus a spread. Until this many scores have been seen there is no bar, and the lanes skip.", "20.", "Higher waits for more data."),
  "strategies.xBar.sdMult": e("X bar: Spread (times)", "The bar is the median of recent X scores plus this many standard deviations.", "1.", "Higher is stricter."),
  "strategies.xBar.window": e("X bar: Scores kept", "How many recent scores the running median uses.", "200.", "Longer is steadier."),
  "strategies.setuhDip.enabled": e("Community dip (Setuh): On", "Switches this paper lane on or off. Off means it never buys. Source: Setuh, \"How I Turned $50 into $500,000\" (his stated rule, not a verified result).", "on, until the Strategy Lab shows it losing.", "Use the switch in Settings, Strategy Lab."),
  "strategies.setuhDip.style": e("Community dip (Setuh): Lane name", "The name this lane uses in the journal, the stats and the Obsidian tag.", "leave as it is.", "Fixed."),
  "strategies.setuhDip.maxAgeMins": e("Community dip (Setuh): Oldest coin (min)", "Only coins younger than this. Setuh: under 40 minutes.", "40.", "Change it in config.json."),
  "strategies.setuhDip.maxCreatorPct": e("Community dip (Setuh): Dev holding (max %)", "The creator may hold at most this. Setuh: 5%.", "5.", "Change it in config.json."),
  "strategies.setuhDip.maxInsidersPct": e("Community dip (Setuh): Insiders (max %)", "Share of the supply held by launch-group insiders. Setuh: 20%. Not measured means skip.", "20.", "Change it in config.json."),
  "strategies.setuhDip.minTraders": e("Community dip (Setuh): Real traders (min)", "Distinct wallets that are not bots. Setuh: at least 10.", "10.", "Change it in config.json."),
  "strategies.setuhDip.botTradeCount": e("Community dip (Setuh): Bot trade count", "A wallet with this many trades on the coin counts as a bot, not a trader. Our reading of \"non-bot\".", "25.", "Change it in config.json."),
  "strategies.setuhDip.minMcapSol": e("Community dip (Setuh): Market cap (min SOL)", "Setuh: at least $8k. Kept as 55 SOL so the line does not move with the SOL price (about $150 gives $8.2k).", "55.", "Change it in config.json."),
  "strategies.setuhDip.minAthMult": e("Community dip (Setuh): High over launch (times)", "The coin must have made an all-time high of at least this many times its launch price. Setuh: 2x.", "2.", "Change it in config.json."),
  "strategies.setuhDip.minDipPct": e("Community dip (Setuh): Dip from the high, at least (%)", "Buy only after the price is this far under its all-time high. Setuh: 40%.", "40.", "Change it in config.json."),
  "strategies.setuhDip.maxDipPct": e("Community dip (Setuh): Dip from the high, at most (%)", "A deeper fall is treated as a dead coin. Setuh: 50%.", "50.", "Change it in config.json."),
  "strategies.setuhDip.tp1Pct": e("Community dip (Setuh): First sale at gain (%)", "Sell half at this gain. Setuh: a retrace of about +45%, half off at +40%.", "40.", "Change it in config.json."),
  "strategies.setuhDip.tp1SellPct": e("Community dip (Setuh): First sale size (%)", "Share sold at the first sale.", "50.", "Change it in config.json."),
  "strategies.setuhDip.trailPct": e("Community dip (Setuh): Trailing stop (%)", "Trail on the rest. Setuh: 15%.", "15.", "Change it in config.json."),
  "strategies.setuhDip.stopPct": e("Community dip (Setuh): Leave at once under (%)", "Setuh: leave at once if the price is under the entry by more than the fees plus 2% (\"never be married\"). Fees are about 4.5% round trip, so -6.5.", "-6.5.", "Change it in config.json."),
  "strategies.setuhDip.sizeSol": e("Community dip (Setuh): Trade size (SOL)", "Fixed paper size. Setuh sizes 10 to 20% of a small port; ours is fixed and capped by our risk limits so lanes compare.", "0.1.", "Change it in config.json."),
  "strategies.setuhDip.maxHoldSeconds": e("Community dip (Setuh): Longest hold (s)", "Sell everything after this long.", "1800.", "Change it in config.json."),
  "strategies.setuhDip.maxOpen": e("Community dip (Setuh): Most open positions", "How many positions this lane may hold at once.", "3.", "Change it in config.json."),
  "strategies.montyDipEntry.enabled": e("Pullback entry (Monty): On", "Switches this paper lane on or off. Off means it never buys. Source: Monty, \"Full Memecoin Trading Course\" (the same idea from Insentos and TJR; their stated rules, not verified results).", "on, until the Strategy Lab shows it losing.", "Use the switch in Settings, Strategy Lab."),
  "strategies.montyDipEntry.style": e("Pullback entry (Monty): Lane name", "The name this lane uses in the journal, the stats and the Obsidian tag.", "leave as it is.", "Fixed."),
  "strategies.montyDipEntry.signalBuyers": e("Pullback entry (Monty): Signal: buyers", "The momentum signal: this many distinct buyers within the signal window.", "25.", "Change it in config.json."),
  "strategies.montyDipEntry.signalWindowSecs": e("Pullback entry (Monty): Signal window (s)", "Length of the signal window.", "60.", "Change it in config.json."),
  "strategies.montyDipEntry.signalRatio": e("Pullback entry (Monty): Signal: buys over sells", "Buy count over sell count needed for the signal.", "2.", "Change it in config.json."),
  "strategies.montyDipEntry.minPullbackPct": e("Pullback entry (Monty): Pullback, at least (%)", "Do not buy the spike: wait for at least this much pullback from the top. Monty: 10 to 20%.", "10.", "Change it in config.json."),
  "strategies.montyDipEntry.maxPullbackPct": e("Pullback entry (Monty): Pullback, at most (%)", "A deeper fall is not the dip to buy.", "20.", "Change it in config.json."),
  "strategies.montyDipEntry.windowSecs": e("Pullback entry (Monty): Pullback time (s)", "The pullback must come within this long of the signal. Monty: about 3 minutes.", "180.", "Change it in config.json."),
  "strategies.montyDipEntry.verticalMult": e("Pullback entry (Monty): Vertical move (times)", "A move this big in one go with no pullback is skipped (5k to 20k is 4x).", "4.", "Change it in config.json."),
  "strategies.montyDipEntry.tp1Pct": e("Pullback entry (Monty): Initials out at gain (%)", "Sell the initial stake here. TJR and Insentos: at 2x (+100%). The 3x arm uses +200% (Monty: initials at 3 to 5x).", "100 (or 200 for the 3x arm).", "Change it in config.json."),
  "strategies.montyDipEntry.tp1SellPct": e("Pullback entry (Monty): Initials share (%)", "Share sold at the first sale.", "50.", "Change it in config.json."),
  "strategies.montyDipEntry.trailPct": e("Pullback entry (Monty): Trailing stop (%)", "Trail on the rest.", "25.", "Change it in config.json."),
  "strategies.montyDipEntry.stopPct": e("Pullback entry (Monty): Stop loss (%)", "Sell everything when the position is this far down.", "-30.", "Change it in config.json."),
  "strategies.montyDipEntry.sizeSol": e("Pullback entry (Monty): Trade size (SOL)", "Fixed paper size. Monty says 10 to 15% of the port at most; ours is fixed and capped by our risk limits so lanes compare.", "0.1.", "Change it in config.json."),
  "strategies.montyDipEntry.maxHoldSeconds": e("Pullback entry (Monty): Longest hold (s)", "Sell everything after this long.", "900.", "Change it in config.json."),
  "strategies.montyDipEntry.maxOpen": e("Pullback entry (Monty): Most open positions", "How many positions this lane may hold at once.", "3.", "Change it in config.json."),
  "strategies.montyDipEntry3x.enabled": e("Pullback entry, initials at 3x: On", "Switches this paper lane on or off. Off means it never buys. Source: Monty, \"Full Memecoin Trading Course\" (the same idea from Insentos and TJR; their stated rules, not verified results).", "on, until the Strategy Lab shows it losing.", "Use the switch in Settings, Strategy Lab."),
  "strategies.montyDipEntry3x.style": e("Pullback entry, initials at 3x: Lane name", "The name this lane uses in the journal, the stats and the Obsidian tag.", "leave as it is.", "Fixed."),
  "strategies.montyDipEntry3x.signalBuyers": e("Pullback entry, initials at 3x: Signal: buyers", "The momentum signal: this many distinct buyers within the signal window.", "25.", "Change it in config.json."),
  "strategies.montyDipEntry3x.signalWindowSecs": e("Pullback entry, initials at 3x: Signal window (s)", "Length of the signal window.", "60.", "Change it in config.json."),
  "strategies.montyDipEntry3x.signalRatio": e("Pullback entry, initials at 3x: Signal: buys over sells", "Buy count over sell count needed for the signal.", "2.", "Change it in config.json."),
  "strategies.montyDipEntry3x.minPullbackPct": e("Pullback entry, initials at 3x: Pullback, at least (%)", "Do not buy the spike: wait for at least this much pullback from the top. Monty: 10 to 20%.", "10.", "Change it in config.json."),
  "strategies.montyDipEntry3x.maxPullbackPct": e("Pullback entry, initials at 3x: Pullback, at most (%)", "A deeper fall is not the dip to buy.", "20.", "Change it in config.json."),
  "strategies.montyDipEntry3x.windowSecs": e("Pullback entry, initials at 3x: Pullback time (s)", "The pullback must come within this long of the signal. Monty: about 3 minutes.", "180.", "Change it in config.json."),
  "strategies.montyDipEntry3x.verticalMult": e("Pullback entry, initials at 3x: Vertical move (times)", "A move this big in one go with no pullback is skipped (5k to 20k is 4x).", "4.", "Change it in config.json."),
  "strategies.montyDipEntry3x.tp1Pct": e("Pullback entry, initials at 3x: Initials out at gain (%)", "Sell the initial stake here. TJR and Insentos: at 2x (+100%). The 3x arm uses +200% (Monty: initials at 3 to 5x).", "100 (or 200 for the 3x arm).", "Change it in config.json."),
  "strategies.montyDipEntry3x.tp1SellPct": e("Pullback entry, initials at 3x: Initials share (%)", "Share sold at the first sale.", "50.", "Change it in config.json."),
  "strategies.montyDipEntry3x.trailPct": e("Pullback entry, initials at 3x: Trailing stop (%)", "Trail on the rest.", "25.", "Change it in config.json."),
  "strategies.montyDipEntry3x.stopPct": e("Pullback entry, initials at 3x: Stop loss (%)", "Sell everything when the position is this far down.", "-30.", "Change it in config.json."),
  "strategies.montyDipEntry3x.sizeSol": e("Pullback entry, initials at 3x: Trade size (SOL)", "Fixed paper size. Monty says 10 to 15% of the port at most; ours is fixed and capped by our risk limits so lanes compare.", "0.1.", "Change it in config.json."),
  "strategies.montyDipEntry3x.maxHoldSeconds": e("Pullback entry, initials at 3x: Longest hold (s)", "Sell everything after this long.", "900.", "Change it in config.json."),
  "strategies.montyDipEntry3x.maxOpen": e("Pullback entry, initials at 3x: Most open positions", "How many positions this lane may hold at once.", "3.", "Change it in config.json."),
  "filters.signals.enabled": e("Signals: On", "Measure the graded signals on every coin and log them (decision stage \"signals\").", "on.", "Turn off in config.json."),
  "filters.signals.volumeMinRatio": e("Signals: Volume over market cap (min)", "Spyzer: a coin under an hour old with less cumulative volume than this share of its market cap is suspect.", "0.5.", "Change it in config.json."),
  "filters.signals.volumeMaxAgeMins": e("Signals: Volume rule: coin age (min)", "The volume rule applies to coins younger than this. Spyzer: 1 hour.", "60.", "Change it in config.json."),
  "filters.signals.blockVolume": e("Signals: Volume rule may block", "Off by default: market cap on a curve is virtual (about 30 SOL at launch), so almost every coin in its first minutes has under half of it traded and blocking would stop nearly every coin. The ratio is still logged on every coin, so the Lab and the learning loop can count what it would block.", "off until you want to test it.", "Set true in config.json."),
  "filters.signals.similarityCv": e("Signals: Holder balance similarity", "Setuh: top holders whose wallet SOL balances differ by less than this (coefficient of variation) look like one person.", "0.15.", "Change it in config.json."),
  "filters.signals.similarityTop": e("Signals: Holders compared", "How many of the top non-curve holders are compared. Setuh: 5.", "5.", "Change it in config.json."),
  "filters.signals.similarityBlockOf": e("Signals: Matching holders that block", "Block when at least this many of the top 5 match. Setuh: 4 of 5.", "4.", "Change it in config.json."),
  "filters.signals.fundingWindowMins": e("Signals: Funding cluster window (min)", "Setuh: top holders first funded within this window look like one funder.", "60.", "Change it in config.json."),
  "filters.signals.fundingBlockOf": e("Signals: Clustered holders that block", "Block when at least this many of the top 5 holders were first funded in the window.", "4.", "Change it in config.json."),
  "filters.signals.onewayMult": e("Signals: One-way candle (times)", "Setuh: a price this many times the launch price within the first seconds with no sells is a bundle.", "2.", "Change it in config.json."),
  "filters.signals.onewaySecs": e("Signals: One-way candle window (s)", "The first seconds that count. Setuh: about 10 to 20.", "20.", "Change it in config.json."),
  "filters.signals.bottedSizeCv": e("Signals: Botted chart: size spread", "Spyzer: trade sizes with a spread (coefficient of variation) under this are near-identical. A staircase chart on top of that blocks.", "0.08.", "Change it in config.json."),
  "filters.signals.top1FlagPct": e("Signals: Biggest holder: flag (%)", "Spyzer: the biggest holder that is not the curve, above this is flagged.", "3.5.", "Change it in config.json."),
  "filters.signals.top1BlockPct": e("Signals: Biggest holder: block (%)", "Above this the coin is blocked.", "8.", "Change it in config.json."),
  "filters.signals.top10FlagPct": e("Signals: Top 10 holders: flag (%)", "Spyzer: the top 10 non-curve holders together, above this is flagged.", "20.", "Change it in config.json."),
  "filters.signals.top10BlockPct": e("Signals: Top 10 holders: block (%)", "Above this the coin is blocked.", "35.", "Change it in config.json."),
  "filters.signals.feesMinSol": e("Signals: Fees paid (min SOL)", "TJR and Insentos (the Axiom global fees paid filter): fees paid by all traders, estimated from the decoded volume times the fee rate.", "1.5.", "Change it in config.json."),
  "filters.signals.feesRequiredProgressPct": e("Signals: Fees rule applies from (%)", "The fees rule blocks only coins at or past this curve progress (near or after migration). Logged for every coin.", "80.", "Change it in config.json."),
  "filters.signals.holderRpcChecks": e("Signals: Holder balance and funding checks", "Reads the SOL balance and the first-funding time of the top 5 holders (about 2 to 3 node calls each, cached per wallet, at most 2 at once) to measure the two holder signals. It runs only for a coin that a lane is about to buy, never for every launch. If a read fails the signal says \"not measured\" and never blocks.", "on.", "Set false in config.json to save node calls."),
  "strategies.watchMaxMinutes": e("Longest watch (minutes)", "How long the strategy lanes keep watching a coin before giving up.", "30.", "Longer catches late moves but uses more memory."),
  "strategies.idleDropMinutes": e("Quiet coin drop (minutes)", "Stop watching a coin with no trades for this long.", "4.", "Shorter frees memory sooner."),
  "strategies.autoPause.enabled": e("Auto-pause", "Pauses a lane by itself when its 95% range of the mean return is fully below 0 after enough trades.", "on.", "Off keeps losing lanes running."),
  "strategies.autoPause.minTrades": e("Auto-pause trades", "The fewest closed trades before a lane can be paused.", "30.", "Higher judges on more trades."),
  "strategies.autoPause.includeMomentum": e("Auto-pause momentum too", "Whether the baseline momentum lane can also be paused.", "off, so the baseline keeps running.", "Turn on to let it pause too."),
  "strategies.allocator.enabled": e("Allocator", "Scales each paper lane's size and open positions by how its trades did after fees, separately for Hot, Normal and Cold market modes. Winners keep their full size, clear losers drop to the minimum, new lanes explore at a small size. It never goes above a lane's own size.", "on.", "Off makes every lane trade its own size. Also in Settings, Strategy Lab."),
  "strategies.allocator.explorationFloorPct": e("Allocator: Exploration floor (%)", "The smallest share of its size a new or losing lane keeps, so it keeps getting trades. It never drops under the smallest size that passes the fee check.", "5.", "Higher explores more."),
  "strategies.allocator.minTrades": e("Allocator: Trades before a lane is judged", "Closed paper trades a lane needs, overall and in each market mode, before it is called a winner or a loser.", "30.", "Higher judges on more trades."),
  "strategies.lab.delaysMs": e("Lab fill delays (ms)", "The Strategy Lab fills every signal this long after it, once per delay.", "1000 and 2500.", "Longer delays are closer to a slow real fill."),
  "strategies.lab.minTrades": e("Lab trades for a verdict", "A lane needs this many trades in the replay before it gets a verdict.", "30.", "Higher is safer."),
  "strategies.lab.defaultDays": e("Lab days", "How many recorded days a replay uses. 0 means everything recorded.", "0.", "Lower runs faster."),
  "strategies.lab.buyFailPct": e("Lab buy fail (%)", "Share of replay buys that fail, like real ones.", "10.", "Higher is more cautious."),
  "strategies.lab.sellFailPct": e("Lab sell fail (%)", "Share of replay sells that fail first and are retried.", "15.", "Higher is more cautious."),
  "strategies.metaBeta.enabled": e("Meta beta: On", "Narrative lane. Buys a smaller coin of an active meta (3 or more coins on one theme within 60 minutes) that is not the runner, at most 10% of the runner's market cap, with rising buys, after every Scam Shield check. Exits: half off at +100%, trail 25%, -30% stop, and out when the runner is 40% under its peak. Sources: Megga (\"one main runner and betas\"), Monty (\"a well-made beta play for a clean 2-3x\") and Spyzer (\"a beta reaches at most about 10% of the runner's market cap\"): their stated rules, not verified results. Every number is our guess.", "on, until the Strategy Lab shows it losing.", "Use the switch in Settings, Strategy Lab."),
  "strategies.metaBeta.style": e("Meta beta: Lane name", "The name this lane uses in the journal, the stats and the Obsidian tag.", "leave as it is.", "Fixed."),
  "strategies.metaBeta.maxRunnerMcapPct": e("Meta beta: Largest share of the runner's market cap (%)", "A beta stays under this share of the runner's market cap. Spyzer: about 10%.", "10.", "Change it in config.json."),
  "strategies.metaBeta.minBuyers": e("Meta beta: Buyers in the window", "Distinct buyers needed in the last window. Buys must also be rising against the window before.", "6.", "Change it in config.json."),
  "strategies.metaBeta.windowSecs": e("Meta beta: Window (s)", "The window the buyers and the rising buys are counted over.", "60.", "Change it in config.json."),
  "strategies.metaBeta.tp1Pct": e("Meta beta: First sale at gain (%)", "Sell a share at this gain.", "as shipped.", "Change it in config.json."),
  "strategies.metaBeta.tp1SellPct": e("Meta beta: First sale share (%)", "The share sold at the first sale.", "50.", "Change it in config.json."),
  "strategies.metaBeta.trailPct": e("Meta beta: Trailing stop (%)", "Trail on what is left after the first sale.", "as shipped.", "Change it in config.json."),
  "strategies.metaBeta.stopPct": e("Meta beta: Stop loss (%)", "Sell everything when the position is this far down.", "as shipped.", "Closer to 0 loses less per trade but stops out more often."),
  "strategies.metaBeta.runnerDropExitPct": e("Meta beta: Runner drop that sells (%)", "Sell everything when the runner of the meta is this far under its peak: the meta is dying.", "40.", "Change it in config.json."),
  "strategies.metaBeta.sizeSol": e("Meta beta: Trade size (SOL)", "The fixed size of every trade in this lane. In a Cold market it is halved.", "0.1.", "Fixed so lanes compare fairly."),
  "strategies.metaBeta.maxHoldSeconds": e("Meta beta: Longest hold (s)", "Sell everything after this long.", "as shipped.", "Lower sells earlier."),
  "strategies.metaBeta.maxOpen": e("Meta beta: Most open positions", "How many positions this lane may hold at once. In a Cold market it is halved (at least 1).", "as shipped.", "Lower risks less at once."),
  "strategies.xThesis.enabled": e("X thesis: On", "Paper lane. Looks at a coin a followed X account just named (its address, or a ticker that matches exactly one live coin). It never buys the spike the post causes: it buys within 10 minutes of the post, either in the first 2 minutes while the price moved less than 25%, or after a pullback of at least 10% from the high since the post, with the coin's market cap under the limit. It is not copy trading, and Scam Shield runs first like for every lane.", "on. It does nothing until you follow an account.", "Use the switch in Settings, Strategy Lab."),
  "strategies.xThesis.style": e("X thesis: Lane name", "The name this lane uses in the journal, the stats and the Obsidian tag.", "leave as it is.", "Fixed."),
  "strategies.xThesis.entryWindowMins": e("X thesis: Minutes after the post", "The lane buys only this long after the post.", "10.", "Shorter avoids late entries; the learning loop may move it 20%."),
  "strategies.xThesis.minPullbackPct": e("X thesis: Pullback needed (%)", "After the first minutes, buy only when the price is this far under its high since the post.", "10.", "Higher waits for deeper dips and trades less."),
  "strategies.xThesis.fastWindowSecs": e("X thesis: Fast window (s)", "Right after the post, the lane may buy without a pullback for this long.", "120.", "Lower skips the fast entry."),
  "strategies.xThesis.maxMoveFastPct": e("X thesis: Largest move in the fast window (%)", "In the fast window the lane buys only if the price moved less than this since the post.", "25.", "Lower avoids more of the spike."),
  "strategies.xThesis.maxMcapSol": e("X thesis: Largest market cap (SOL)", "The coin's own market cap must be at most this.", "100.", "Lower keeps to smaller coins."),
  "strategies.xThesis.tp1Pct": e("X thesis: First sale at gain (%)", "Sell half at this gain.", "60.", "Change it in config.json."),
  "strategies.xThesis.tp1SellPct": e("X thesis: First sale share (%)", "The share sold at the first sale.", "50.", "Change it in config.json."),
  "strategies.xThesis.trailPct": e("X thesis: Trailing stop (%)", "Trail on what is left after the first sale.", "20.", "Change it in config.json."),
  "strategies.xThesis.stopPct": e("X thesis: Stop loss (%)", "Sell everything when the position is this far down.", "-25.", "Closer to 0 loses less per trade but stops out more often."),
  "strategies.xThesis.sizeSol": e("X thesis: Trade size (SOL)", "The size of every trade in this lane before the allocator steers it. Small on purpose.", "0.06.", "Fixed so lanes compare fairly."),
  "strategies.xThesis.maxHoldSeconds": e("X thesis: Longest hold (s)", "Sell everything after this long.", "1200.", "Lower sells earlier."),
  "strategies.xThesis.maxOpen": e("X thesis: Most open positions", "How many positions this lane may hold at once.", "2.", "Lower risks less at once."),
  "learning.explore.enabled": e("Exploration budget: On", "Lets the learning loop loosen the most-blocking entry gate of a lane with no trade for hours, one small step at a time, inside the usual 20% limit. Paper mode only. Never Scam Shield, sizes or loss limits.", "on.", "Use the switch in Settings, Strategy Lab."),
  "learning.explore.idleHours": e("Exploration budget: Quiet hours", "A lane with no trade for this long is explored.", "6.", "Higher explores less."),
  "learning.explore.stepPct": e("Exploration budget: Step (%)", "One step moves a gate by this share of its shipped value.", "5.", "Smaller is gentler."),
  "learning.explore.stepEveryMins": e("Exploration budget: Minutes between steps", "At most one step per lane in this time.", "60.", "Higher is slower."),
  "learning.explore.targetTradesPerDay": e("Target trades per day", "A soft goal for paper trades, all lanes together. No limit changes with it.", "30.", "Set it in Settings, Strategy Lab."),
  "xMonitor.follow.enabled": e("Followed accounts: On", "Reads the recent posts of the X accounts you follow as a thesis and narrative source. Not copy trading.", "on.", "Add accounts in Settings, X Monitor."),
  "xMonitor.follow.sharePct": e("Followed accounts: Share of the hourly pages (%)", "The most of the hourly page budget the followed accounts may use. Never above 60.", "40.", "Lower leaves more pages for coin checks."),
  "xMonitor.follow.minPollMins": e("Followed accounts: Minutes between reads of one account", "Each account is read at most this often. Never under 10.", "10.", "Higher is gentler on the spare account."),
  "xMonitor.follow.boostMax": e("Followed accounts: Most points for a coin", "The most a coin's score can get from followed accounts. Never above 6.", "6.", "Lower trusts the posts less."),
  "xMonitor.follow.muteMinSignals": e("Followed accounts: Signals before a mute", "An account is muted by the app only after this many judged signals.", "15.", "Higher gives an account more time."),
  "xMonitor.follow.muteBelowHitPct": e("Followed accounts: Hit rate that mutes (%)", "Below this hit rate after enough signals the account is muted. You can undo it.", "30.", "Lower mutes less."),
  "strategies.metaRunnerDip.enabled": e("Meta runner dip: On", "Narrative lane. Buys the runner of an active meta (its highest market cap coin) on a 40 to 50% dip from its high, after a high of at least 2x the launch price: Setuh's dip rule applied to the meta leader. Stated rule, not a verified result.", "on, until the Strategy Lab shows it losing.", "Use the switch in Settings, Strategy Lab."),
  "strategies.metaRunnerDip.style": e("Meta runner dip: Lane name", "The name this lane uses in the journal, the stats and the Obsidian tag.", "leave as it is.", "Fixed."),
  "strategies.metaRunnerDip.minDipPct": e("Meta runner dip: Dip from the high, at least (%)", "Buy only after the runner is this far under its high. Setuh: 40%.", "40.", "Change it in config.json."),
  "strategies.metaRunnerDip.maxDipPct": e("Meta runner dip: Dip from the high, at most (%)", "A deeper fall means the runner is breaking down and the lane skips it.", "50.", "Change it in config.json."),
  "strategies.metaRunnerDip.minAthMult": e("Meta runner dip: High over launch (times)", "The runner must have made a high at least this many times its launch price.", "2.", "Change it in config.json."),
  "strategies.metaRunnerDip.tp1Pct": e("Meta runner dip: First sale at gain (%)", "Sell a share at this gain.", "as shipped.", "Change it in config.json."),
  "strategies.metaRunnerDip.tp1SellPct": e("Meta runner dip: First sale share (%)", "The share sold at the first sale.", "50.", "Change it in config.json."),
  "strategies.metaRunnerDip.trailPct": e("Meta runner dip: Trailing stop (%)", "Trail on what is left after the first sale.", "as shipped.", "Change it in config.json."),
  "strategies.metaRunnerDip.stopPct": e("Meta runner dip: Stop loss (%)", "Sell everything when the position is this far down.", "as shipped.", "Closer to 0 loses less per trade but stops out more often."),
  "strategies.metaRunnerDip.sizeSol": e("Meta runner dip: Trade size (SOL)", "The fixed size of every trade in this lane. In a Cold market it is halved.", "0.1.", "Fixed so lanes compare fairly."),
  "strategies.metaRunnerDip.maxHoldSeconds": e("Meta runner dip: Longest hold (s)", "Sell everything after this long.", "as shipped.", "Lower sells earlier."),
  "strategies.metaRunnerDip.maxOpen": e("Meta runner dip: Most open positions", "How many positions this lane may hold at once. In a Cold market it is halved (at least 1).", "as shipped.", "Lower risks less at once."),
  "strategies.setuhPresetMomentum.enabled": e("Momentum, Setuh preset: On", "The same momentum entry as the baseline lane (score at the observation window plus the entry gates) behind Setuh's Axiom preset, so the Lab can compare the presets. Exits are the baseline momentum exits. The preset numbers are what Setuh says he uses, not a verified result.", "on, until the Strategy Lab shows it losing.", "Use the switch in Settings, Strategy Lab."),
  "strategies.setuhPresetMomentum.style": e("Momentum, Setuh preset: Lane name", "The name this lane uses in the journal, the stats and the Obsidian tag.", "leave as it is.", "Fixed."),
  "strategies.setuhPresetMomentum.preset": e("Momentum, Setuh preset: Preset", "The trader preset this lane runs behind: setuh or tjr.", "setuh.", "Change it in config.json."),
  "strategies.setuhPresetMomentum.decideWithinSecs": e("Momentum, Setuh preset: Decide within (s)", "The momentum entry is decided in the observation window; the lane keeps looking this long after the minimum age.", "60.", "Change it in config.json."),
  "strategies.setuhPresetMomentum.sizeSol": e("Momentum, Setuh preset: Trade size (SOL)", "The fixed size of every trade in this lane. In a Cold market it is halved.", "0.1.", "Fixed so lanes compare fairly."),
  "strategies.setuhPresetMomentum.maxHoldSeconds": e("Momentum, Setuh preset: Longest hold (s)", "Sell everything after this long.", "as shipped.", "Lower sells earlier."),
  "strategies.setuhPresetMomentum.maxOpen": e("Momentum, Setuh preset: Most open positions", "How many positions this lane may hold at once. In a Cold market it is halved (at least 1).", "as shipped.", "Lower risks less at once."),
  "strategies.tjrPresetMomentum.enabled": e("Momentum, TJR and Insentos preset: On", "The same momentum entry as the baseline lane behind the Axiom preset TJR and Insentos say they use. Exits are the baseline momentum exits. Stated numbers, not a verified result.", "on, until the Strategy Lab shows it losing.", "Use the switch in Settings, Strategy Lab."),
  "strategies.tjrPresetMomentum.style": e("Momentum, TJR and Insentos preset: Lane name", "The name this lane uses in the journal, the stats and the Obsidian tag.", "leave as it is.", "Fixed."),
  "strategies.tjrPresetMomentum.preset": e("Momentum, TJR and Insentos preset: Preset", "The trader preset this lane runs behind: setuh or tjr.", "tjr.", "Change it in config.json."),
  "strategies.tjrPresetMomentum.decideWithinSecs": e("Momentum, TJR and Insentos preset: Decide within (s)", "The momentum entry is decided in the observation window; the lane keeps looking this long after the minimum age.", "60.", "Change it in config.json."),
  "strategies.tjrPresetMomentum.sizeSol": e("Momentum, TJR and Insentos preset: Trade size (SOL)", "The fixed size of every trade in this lane. In a Cold market it is halved.", "0.1.", "Fixed so lanes compare fairly."),
  "strategies.tjrPresetMomentum.maxHoldSeconds": e("Momentum, TJR and Insentos preset: Longest hold (s)", "Sell everything after this long.", "as shipped.", "Lower sells earlier."),
  "strategies.tjrPresetMomentum.maxOpen": e("Momentum, TJR and Insentos preset: Most open positions", "How many positions this lane may hold at once. In a Cold market it is halved (at least 1).", "as shipped.", "Lower risks less at once."),
  "strategies.meta.enabled": e("Meta detection: On", "Groups live coins into themes by the words of their name, ticker and description and by the X post, community or account they link, and finds metas.", "on.", "Set false in config.json."),
  "strategies.meta.windowMins": e("Meta detection: Window (min)", "Coins launched within this many minutes count together. Our guess: 60.", "60.", "Change it in config.json."),
  "strategies.meta.minCoins": e("Meta detection: Coins needed", "A meta is at least this many coins on one theme.", "3.", "Change it in config.json."),
  "strategies.meta.minVolumeSol": e("Meta detection: Combined volume (SOL)", "The theme's coins together must have traded at least this much for the meta to count as active.", "30.", "Change it in config.json."),
  "strategies.meta.minThemeLen": e("Meta detection: Shortest theme word", "A word shorter than this never names a theme.", "3.", "Change it in config.json."),
  "strategies.meta.vampGuard": e("Meta detection: Vamp guard", "Spyzer, \"is it the right coin yet\": skip a coin when another coin of the same theme matches the theme's name or link better and is gaining.", "on.", "Set false in config.json."),
  "strategies.meta.keepMins": e("Meta detection: Keep (min)", "Reserved: how long a quiet meta stays on the list.", "30.", "Change it in config.json."),
  "strategies.structure.candleSecs": e("Market structure: Candle (s)", "Spyzer: an uptrend is higher highs and higher lows, do not catch a falling knife. The structure is read on candles of this length and logged on every coin as a graded signal.", "15.", "Change it in config.json."),
  "strategies.recheck.everySecs": e("Re-check while holding: Every (s)", "Spyzer: the difference between what you would buy now and what you hold is what you sell. The lane's own entry check is re-run this often on each open position (for the lanes that have it on).", "30.", "Change it in config.json."),
  "strategies.recheck.belowPctOfThreshold": e("Re-check while holding: Fails below (%)", "If the entry strength is under this share of the lane's entry bar, or the structure turned bearish, half is sold, once.", "50.", "Change it in config.json."),
  "strategies.recheck.sellFraction": e("Re-check while holding: Share sold", "The share of what is left that is sold when the re-check fails.", "0.5.", "Change it in config.json."),
  "strategies.presets.finalStretchFromPct": e("Presets: Final stretch from (%)", "Our reading of Axiom's columns: a coin at or above this curve progress counts as final stretch for the presets, below it as new pairs.", "40.", "Change it in config.json."),
  "strategies.laneOptions": e("Lane options", "Per lane overrides of the structure filter, the re-check and the preset (none, setuh, tjr). Set from Settings, Strategy Lab, Trader presets.", "empty: the shipped defaults.", "Use Settings, Strategy Lab."),
  "strategies.presets.setuh.newPairsMinMcapUsd": e("Setuh preset: New pairs: market cap at least ($)", "Setuh's preset: $7k. A stated rule, not a verified result.", "as stated.", "Change it in config.json."),
  "strategies.presets.setuh.finalStretchMaxAgeMins": e("Setuh preset: Final stretch: age at most (min)", "Setuh's preset: 40 minutes. A stated rule, not a verified result.", "as stated.", "Change it in config.json."),
  "strategies.presets.setuh.finalStretchMaxDevPct": e("Setuh preset: Final stretch: dev holding at most (%)", "Setuh's preset: 5%. A stated rule, not a verified result.", "as stated.", "Change it in config.json."),
  "strategies.presets.setuh.finalStretchMaxInsidersPct": e("Setuh preset: Final stretch: insiders at most (%)", "Setuh's preset: 20%. Where insiders are not measured (the Lab replay) this one filter is skipped. A stated rule, not a verified result.", "as stated.", "Change it in config.json."),
  "strategies.presets.setuh.finalStretchMinProTraders": e("Setuh preset: Final stretch: pro traders at least", "Setuh's preset: 10. Axiom has a list of pro traders and we do not, so real traders on the coin stand in for it. A stated rule, not a verified result.", "as stated.", "Change it in config.json."),
  "strategies.presets.setuh.finalStretchMinMcapUsd": e("Setuh preset: Final stretch: market cap at least ($)", "Setuh's preset: $8k. A stated rule, not a verified result.", "as stated.", "Change it in config.json."),
  "strategies.presets.setuh.proTraderBotTradeCount": e("Setuh preset: Wallet counted as a bot at trades", "A wallet with this many trades on the coin is not counted as a real trader. A stated rule, not a verified result.", "as stated.", "Change it in config.json."),
  "strategies.presets.tjr.newPairsMinVolumeUsd": e("TJR and Insentos preset: New pairs: volume at least ($)", "TJR and Insentos: $50. A stated rule, not a verified result.", "as stated.", "Change it in config.json."),
  "strategies.presets.tjr.finalStretchMinMcapUsd": e("TJR and Insentos preset: Final stretch: market cap at least ($)", "TJR and Insentos: $15k. A stated rule, not a verified result.", "as stated.", "Change it in config.json."),
  "strategies.presets.tjr.migratedMinLiquidityUsd": e("TJR and Insentos preset: Migrated: liquidity at least ($)", "TJR and Insentos: $1k. Our lanes buy only on the curve, so this never applies to them. A stated rule, not a verified result.", "as stated.", "Change it in config.json."),
  "strategies.presets.tjr.migratedMinMcapUsd": e("TJR and Insentos preset: Migrated: market cap at least ($)", "TJR and Insentos: $35k. Never applies to our curve-only lanes. A stated rule, not a verified result.", "as stated.", "Change it in config.json."),
  "strategies.presets.tjr.minGlobalFeesSol": e("TJR and Insentos preset: Global fees paid at least (SOL)", "TJR and Insentos: 1.5 SOL (estimated from volume times the fee rate). A stated rule, not a verified result.", "as stated.", "Change it in config.json."),
  "marketMode.enabled": e("Market mode: On", "Reads the SOL price trend, the trench and our own lanes every 10 minutes and sets the mode: Hot, Normal or Cold. Cold halves the trade size, allows half the open positions and pauses the riskiest lanes. Hot is normal size, never above the maximum. Sources: Spyzer (\"read the conditions\", \"slow market, do less\"), Monty and Insentos (\"bear market, fewer runners\"): stated rules, not verified results.", "on.", "Set false in config.json."),
  "marketMode.intervalSecs": e("Market mode: Seconds between readings", "How often the mode is read.", "600 (10 minutes).", "Change it in config.json."),
  "marketMode.coldSizeMult": e("Market mode: Cold: size multiplier", "In a Cold market every trade is this share of its normal size. It cannot be above 1: the dial only reduces risk.", "0.5.", "Change it in config.json."),
  "marketMode.coldOpenMult": e("Market mode: Cold: open positions multiplier", "In a Cold market each lane may hold at most this share of its normal open positions (rounded down, at least 1).", "0.5.", "Change it in config.json."),
  "marketMode.coldPausedLanes": e("Market mode: Cold: paused lanes", "The riskiest lanes, the fresh-launch lanes, do not enter while the market is Cold.", "as shipped.", "Change it in config.json."),
  "marketMode.hotPoints": e("Market mode: Points for Hot", "Hot at or above this many points (each factor gives -1, 0 or +1).", "2.", "Change it in config.json."),
  "marketMode.coldPoints": e("Market mode: Points for Cold", "Cold at or below minus this many points.", "2.", "Change it in config.json."),
  "marketMode.sol24hDownPct": e("Market mode: SOL 24 h: cold at or under (%)", "SOL down this much in 24 hours is a cold point.", "-5.", "Change it in config.json."),
  "marketMode.sol24hUpPct": e("Market mode: SOL 24 h: hot at or over (%)", "SOL up this much in 24 hours is a hot point.", "5.", "Change it in config.json."),
  "marketMode.sol7dDownPct": e("Market mode: SOL 7 days: cold at or under (%)", "SOL down this much in 7 days is a cold point. The app keeps its own price samples, so this needs a week of running.", "-10.", "Change it in config.json."),
  "marketMode.sol7dUpPct": e("Market mode: SOL 7 days: hot at or over (%)", "SOL up this much in 7 days is a hot point.", "10.", "Change it in config.json."),
  "marketMode.launchesColdRatio": e("Market mode: Launches: cold at or under (x baseline)", "Launches per hour, the last 6 hours against the 7 day baseline.", "0.7.", "Change it in config.json."),
  "marketMode.launchesHotRatio": e("Market mode: Launches: hot at or over (x baseline)", "The same ratio, hot side.", "1.3.", "Change it in config.json."),
  "marketMode.reachColdRatio": e("Market mode: Coins reaching 30/50/85 SOL: cold at or under (x baseline)", "The share of coins that got to 30, 50 and 85 SOL in the curve, recent against baseline (the mean of the three ratios).", "0.6.", "Change it in config.json."),
  "marketMode.reachHotRatio": e("Market mode: Coins reaching 30/50/85 SOL: hot at or over (x baseline)", "The same ratio, hot side.", "1.4.", "Change it in config.json."),
  "marketMode.mcapColdRatio": e("Market mode: Median peak market cap: cold at or under (x baseline)", "The median peak market cap of the last 6 hours against the 7 day baseline.", "0.8.", "Change it in config.json."),
  "marketMode.mcapHotRatio": e("Market mode: Median peak market cap: hot at or over (x baseline)", "The same ratio, hot side.", "1.25.", "Change it in config.json."),
  "marketMode.winRateColdPct": e("Market mode: Our win rate: cold under (%)", "The win rate of our own lanes over the last day, under this is a cold point.", "30.", "Change it in config.json."),
  "marketMode.winRateHotPct": e("Market mode: Our win rate: hot at or over (%)", "At or over this is a hot point.", "45.", "Change it in config.json."),
  "marketMode.winRateMinTrades": e("Market mode: Our win rate: trades needed", "Fewer closed trades than this and the factor counts 0.", "20.", "Change it in config.json."),
  "marketMode.winRateHours": e("Market mode: Our win rate: hours", "How far back our own trades are looked at.", "24.", "Change it in config.json."),
  "marketMode.recentHours": e("Market mode: Recent window (hours)", "The recent window of the trench factors.", "6.", "Change it in config.json."),
  "marketMode.baselineDays": e("Market mode: Baseline (days)", "The baseline window of the trench factors.", "7.", "Change it in config.json."),
  "marketMode.minBaselineCoins": e("Market mode: Baseline needs coins", "The trench factors need this many stored coins (and 12 hours) in the baseline, or they count 0 and say so.", "200.", "Change it in config.json."),
  "slicing.enabled": e("Selling in pieces: On", "Selling in pieces (Megga: \"never clip 50% at once, sell into buys\"; Spyzer): when one sell would move the curve price more than the trigger, it goes out in small pieces a few seconds apart, each after a buy trade when one comes. Urgent exits (dev sell, rug, kill switch, stops) are never split. Paper fills simulate it and the slippage saved is logged. Our sizes are small, so it rarely triggers.", "on.", "Set false in config.json."),
  "slicing.triggerImpactPct": e("Selling in pieces: Trigger: price impact over (%)", "A sell that would move the curve price by more than this is split.", "3.", "Change it in config.json."),
  "slicing.chunkImpactPct": e("Selling in pieces: Piece: price impact at most (%)", "Each piece moves the price by at most about this.", "1.", "Change it in config.json."),
  "slicing.maxChunks": e("Selling in pieces: Most pieces", "A sell is never split into more pieces than this.", "12.", "Change it in config.json."),
  "slicing.gapSecsMin": e("Selling in pieces: Gap between pieces, at least (s)", "Pause between two pieces.", "3.", "Change it in config.json."),
  "slicing.gapSecsMax": e("Selling in pieces: Gap between pieces, at most (s)", "Pause between two pieces.", "6.", "Change it in config.json."),
  "slicing.waitForBuySecs": e("Selling in pieces: Wait for a buy (s)", "After the pause, wait up to this long for a buy trade on the coin before the next piece goes out.", "4.", "Change it in config.json."),
  "filters.graded.enabled": e("Launch-slot wallets: Graded check on", "Scam Shield looks at the wallets that bought in the same moment the coin was created. On, it blocks only when they could pull out too much SOL or hold too much supply. Off, any such buyer blocks the coin.", "On.", "Switch off only to be stricter (blocks more coins)."),
  "filters.graded.maxLaunchSlotPullSol": e("Launch-slot wallets: most SOL they could pull (SOL)", "Blocks the coin when the wallets that bought in its creation moment could together sell for more than this much SOL.", "16.", "Lower blocks more coins. Higher lets more through."),
  "filters.graded.maxSingleWalletPullSol": e("Launch-slot wallets: most SOL for one wallet (SOL)", "Blocks the coin when one launch-moment wallet alone could pull out more than this much SOL.", "11.", "Lower blocks more coins."),
  "filters.graded.maxLaunchGroupSupplyPct": e("Launch-slot wallets: most supply held (%)", "Blocks the coin when the launch-moment wallets together hold at least this share of all tokens.", "40.", "Lower blocks more coins."),
  "filters.funder.enabled": e("Funder check on", "Looks at who paid for the creator's wallet. A funder that backed several creators whose coins all died is a warning sign, and the coin is blocked.", "On.", "Switch off to skip this check. More coins pass, including likely rugs."),
  "filters.funder.minLaunches": e("Funder check: creator launches needed", "A creator counts as a serial dead-launcher when it has at least this many launches on record and most of them died.", "2.", "Higher needs a longer record before it counts."),
  "filters.funder.deadShare": e("Funder check: share that died", "The share of a creator's launches that must have died (0.8 is 80%) for it to count as a serial dead-launcher.", "0.8.", "Lower flags more creators."),
  "filters.funder.minBadCreators": e("Funder check: bad creators funded", "A funder is flagged when at least this many other creators it funded are serial dead-launchers.", "2.", "Higher flags fewer funders."),
  "filters.funder.hubCreators": e("Funder check: hub limit", "A wallet that funded more than this many creators is treated as an exchange or faucet and never judged.", "25.", "Higher judges busier funders too."),
  "filters.funder.freshHours": e("Funder check: fresh wallet age (hours)", "A wallet is fresh when its first transaction is younger than this many hours.", "48.", "Higher calls more wallets fresh."),
  "filters.funder.budgetMs": e("Funder check: time allowed (ms)", "How long the lookup may take. If it runs out, the coin is not blocked by this check.", "4000.", "Higher waits longer for the node before giving up."),
  "learning.promotionMinTrades": e("Learning: trades before a lane can be promoted", "A paper lane needs at least this many closed trades before the app may suggest promoting its settings.", "20.", "Higher waits for more evidence. Fewer than 10 is refused."),
  "learning.bootstrapResamples": e("Learning: resamples for the confidence check", "How many times the closed trades are reshuffled to judge whether a result is real or luck. More is steadier but uses more CPU.", "4000.", "Lower runs lighter on a laptop. At least 200."),
  "learning.laneReviewEveryTrades": e("Learning: lane review every (trades)", "Each side lane is reviewed after this many of its own closed trades.", "20.", "Lower reviews more often."),
  "recorder.enabled": e("Feed recorder on", "Saves the raw new-coin and trade feed to daily files so the Strategy Lab can replay real market history. Files stay on this computer.", "On.", "Switch off to stop recording and save disk space. Replays then have nothing new to use."),
  "recorder.retentionDays": e("Feed recorder: days kept", "Daily recording files older than this are deleted.", "14.", "Lower saves disk space."),
  "recorder.maxMegabytes": e("Feed recorder: size limit (MB)", "When the recordings grow past this size the oldest files are deleted first.", "2000.", "Lower saves disk space."),
  "sprint.enabled": e("Deep-curve sprint lane on", "A paper-only lane that buys coins already deep into their climb and sells on reserve drops. It exists to measure an unverified idea.", "On, as paper only.", "Switch off to stop the lane."),
  "sprint.style": e("Deep-curve sprint lane name", "The internal name of the lane in lists and notes.", "deep-sprint.", "Leave as is."),
  "sprint.realSolMin": e("Sprint: real reserve at least (SOL)", "The coin's real SOL reserve must be at least this much to enter.", "39.", "Higher enters later in the climb."),
  "sprint.realSolMax": e("Sprint: real reserve at most (SOL)", "The coin's real SOL reserve must be below this to enter.", "60.", "Lower enters earlier."),
  "sprint.minAgeSlots": e("Sprint: youngest coin (slots)", "The coin must be at least this many network slots old. A slot is about 0.4 seconds.", "40.", "Higher skips younger coins."),
  "sprint.maxAgeSlots": e("Sprint: oldest coin (slots)", "The coin must be no older than this many slots.", "120.", "Lower skips older coins."),
  "sprint.minBuyers": e("Sprint: distinct buyers needed", "Unique buyers needed before entry.", "30.", "Higher asks for a bigger crowd."),
  "sprint.maxLaunchSlotPullSol": e("Sprint: launch-slot pull limit (SOL)", "Blocks the coin when launch-moment wallets could pull out more than this much SOL.", "16.", "Lower blocks more coins."),
  "sprint.maxSingleWalletPullSol": e("Sprint: single wallet pull limit (SOL)", "Blocks the coin when one launch-moment wallet could pull out more than this much SOL.", "11.", "Lower blocks more coins."),
  "sprint.stopBelowEntrySol": e("Sprint: stop when reserve falls below entry (SOL)", "Sells when the real reserve is this many SOL under what it was at entry.", "20.", "Lower sells on smaller drops."),
  "sprint.stopBelowPeakSol": e("Sprint: stop when reserve falls below peak (SOL)", "Sells when the real reserve is this many SOL under its highest point since entry.", "40.", "Lower sells on smaller drops."),
  "sprint.maxHoldSeconds": e("Sprint: longest hold (s)", "The sprint lane sells everything after this long. The main lane's 300 seconds is too short for this lane.", "600.", "Lower sells earlier."),
  "sprint.maxOpen": e("Sprint: most open positions", "The lane holds at most this many coins at once.", "3.", "Lower uses less pretend money at once."),
  "learningMode.enabled": e("Learning mode on", "Lets a paper-only explorer lane trade many small labelled trades so the app can learn which entry gates are too strict. Real-money rules never relax.", "On.", "Switch off to stop the explorer and the gate loosening."),
  "learningMode.startStrictness": e("Learning mode: starting strictness", "How strict the entry gates start, from 0 (loosest) to 1 (shipped values).", "0.3.", "Higher starts closer to the shipped gates."),
  "learningMode.minStrictness": e("Learning mode: lowest strictness", "The dial never goes below this.", "0.", "Raise to keep gates tighter."),
  "learningMode.step": e("Learning mode: largest dial move", "The most the dial may move in one refit, between 0.01 and 0.5.", "0.05.", "Lower moves more slowly."),
  "learningMode.refitEvery": e("Learning mode: refit every (trades)", "The model is refitted and checked after this many closed trades. At least 10.", "100.", "Higher refits less often and uses less CPU."),
  "learningMode.minSamples": e("Learning mode: trades before the first refit", "No refit happens below this many closed trades. At least 30.", "150.", "Higher waits for more evidence."),
  "learningMode.holdoutPct": e("Learning mode: held-out share (%)", "The newest share of trades kept out of fitting and used to judge the model. Between 10 and 50.", "25.", "Higher is a harsher test."),
  "learningMode.bootstrapResamples": e("Learning mode: resamples", "How many reshuffles judge whether a refit is real. At least 200.", "1000.", "Lower runs lighter."),
  "learningMode.looseFactor": e("Learning mode: how much looser at the loosest", "At the loosest setting each gate is this share looser than its shipped value (0 to 0.95).", "0.6.", "Lower keeps gates closer to shipped."),
  "learningMode.retentionDays": e("Learning mode: days of data kept", "Stored entry features and old decisions are dropped after this many days.", "14.", "Lower saves disk space."),
  "learningMode.maxSampleRows": e("Learning mode: most stored rows", "Hard cap on stored entry-feature rows. The oldest go first. At least 1000.", "60000.", "Lower saves disk space."),
  "learningMode.explorer.style": e("Explorer lane name", "The internal name of the paper explorer lane.", "explorer.", "Leave as is."),
  "learningMode.explorer.capPerHour": e("Explorer: most entries per hour", "The explorer never opens more than this many trades in any rolling hour (1 to 120).", "12.", "Lower collects data more slowly and uses less of the node."),
  "learningMode.explorer.sizeSol": e("Explorer: trade size (SOL)", "Pretend SOL per explorer trade. The app raises it if the fee gate needs more.", "0.1.", "Smaller risks less pretend money."),
  "learningMode.explorer.minEntrySecs": e("Explorer: earliest entry (s)", "The explorer enters no earlier than this coin age. At least 10.", "60.", "Higher waits longer before buying."),
  "learningMode.explorer.maxEntrySecs": e("Explorer: latest entry (s)", "The explorer enters no later than this coin age. At most 1800.", "600.", "Lower buys younger coins only."),
  "learningMode.explorer.minTradesPerMin": e("Explorer: trades per minute needed", "The coin must have averaged at least this many trades a minute by its entry moment.", "1.", "Higher asks for livelier coins."),
  "learningMode.explorer.tpPct": e("Explorer: take-profit step (%)", "Sell part of the position when it is up this much.", "50.", "Lower takes profit sooner."),
  "learningMode.explorer.tpSellPct": e("Explorer: share sold at take-profit (%)", "How much of the position is sold at the take-profit step.", "50.", "Higher locks in more."),
  "learningMode.explorer.trailPct": e("Explorer: trailing stop (%)", "Sell the rest when the price falls this far from its high.", "20.", "Lower sells on smaller dips."),
  "learningMode.explorer.stopPct": e("Explorer: stop loss (%)", "Sell when the position is down this much. Type a negative number.", "-25.", "Closer to zero cuts losses sooner."),
  "learningMode.explorer.maxHoldSeconds": e("Explorer: longest hold (s)", "The explorer sells everything after this long.", "600.", "Lower sells earlier."),
  "learningMode.explorer.maxOpen": e("Explorer: most open positions", "The explorer holds at most this many coins at once.", "10.", "Lower uses less memory and pretend money."),
  "learningMode.explorer.holderSamplePct": e("Explorer: share with deep holder checks (%)", "Share of entries that also get the heavy wallet balance and funding reads. The rest use cheap signals. Each deep check costs node calls.", "10.", "Lower is lighter on the node."),
  "xMonitor.follow.maxAccounts": e("Followed X accounts: most accounts", "How many accounts you can follow. Each one uses part of the hourly X budget.", "30.", "Lower uses less of the budget."),
  "xMonitor.follow.maxPostAgeMins": e("Followed X accounts: post age limit (min)", "A post older than this no longer counts as a signal for a coin.", "30.", "Lower only trusts fresher posts."),
  "learning.labExtraExitSets": e("Learning: extra exit tests in the Lab", "When on, the Strategy Lab exit comparison also replays three experimental ways out: sell if still under +10% after 5 minutes, a trailing stop that tightens over 5 minutes, and a sell when buying dries up. They only add rows to the comparison and never change a lane. Each one is another full replay, so it uses more CPU while a comparison runs.", "Off.", "Switch on to see them. Treat results as a hint: the ideas come from public guides, not from studies."),
  "stocks.focus.symbols": e(
    "Stock focus: symbols",
    "The tickers the pretend stock account mainly trades, and the first ones the app subscribes to. SPY and QQQ are index funds (the 500 and the 100 biggest US companies), so one trade is a bet on the whole market, not on one company. Several strategy lanes can hold the same symbol at the same time, so their results are compared on the same moves. Together they never hold more than the stock setting 'most money in one symbol' (50% of the account) in one symbol.",
    "SPY, QQQ. Both trade millions of shares a day with a spread of one cent, which keeps pretend fills close to real ones.",
    "Edit the list in config.json (1 to 10 ticker symbols). The first time the stock account runs it copies this list; after that the saved stock settings win."
  ),
  "stocks.focus.mode": e(
    "Stock focus: mode",
    "focus: trade only the focus symbols, and stream only them (and anything already held), which is light on the laptop and the free data connection. focusPlus: focus symbols get priority and full size; the other core names and the day's gappers are still watched and traded, at the reduced size below. wide: the earlier behavior, 20 core names plus gappers, all at full size. For index funds the lanes use their own thresholds, based on how far SPY and QQQ usually move (a daily range of about 1%, starting values, not measured): gap and go needs a gap of at least 0.4% and a third of the daily range with relative volume 1.2 (stocks: 2%, relative volume 2.0); the opening range lanes count an index fund as in play from relative volume 1.0; relative volume momentum needs 1.2. News momentum is skipped for index funds, because their news is market wide (Fed, CPI, jobs, big company earnings) and moves everything within seconds. The last half hour lane also runs on QQQ (the research paper tested SPY only).",
    "focus. The research behind these lanes is weak to mixed (see docs/stocks-research.md): ORB gains mostly vanish after costs, the SPY last half hour effect was small and is unchecked since 2013. Fewer symbols means each lane collects its paper trades on the instruments with the cheapest fills.",
    "Type focus, focusPlus or wide. Takes effect at the next morning preparation or app restart."
  ),
  "stocks.focus.otherSizeMult": e(
    "Stock focus: size of other names (focusPlus)",
    "In focusPlus mode, names that are not focus symbols get this share of the normal position size and risk. 0.5 means half. Ignored in the other two modes.",
    "0.5. Between 0.1 and 1.",
    "Lower to make the extra names matter less in the results."
  ),
  "stocks.timeTravel.enabled": e("Time Travel: on or off", "After the US market closes the app replays past trading days minute by minute through the same stock strategies, paper fees and fill rules, in a separate replay ledger that is left out of your paper balance, the top bar and the 100 trade review. It stops 30 minutes before the open (or at 8:00 pm and 4:00 am when extended hours trading is on).", "On. It only runs while Stocks is on, the market is closed, the kill switch is off and (by default) the laptop is plugged in.", "Turn it off in Settings, Stocks if you want the laptop fully quiet after hours."),
  "stocks.timeTravel.speed": e("Time Travel: speed", "How many times faster than real time a replay runs. 60 means one replayed minute per second.", "60. Between 1 and 600.", "Lower to use less of the processor."),
  "stocks.timeTravel.pauseOnBattery": e("Time Travel: pause on battery", "Wait while the laptop runs on battery. If the app cannot tell, it counts the laptop as plugged in.", "On.", "Turn off to let it run on battery."),
  "stocks.extendedHours.enabled": e("Extended hours: on or off", "Lets the pretend stock account trade SPY and QQQ before the open (4:00 to 9:30 am New York time) and after the close (4:00 to 8:00 pm, or 1:00 to 5:00 pm after an early close). It trades at half size, only when the spread is tight and the quote is fresh, and every order is a limit order that has to be marketable. The free IEX feed is thin out there, so many setups will not fill. Real money is never involved. While it is on, the stock widgets stay lit with an Extended hours badge, Time Travel waits until 8:00 pm and the data connection stays open from 4:00 am.", "On. It only runs while Stocks is on and the kill switch is off.", "Turn it off in Settings, Stocks to go back to regular hours only."),
  "stocks.extendedHours.pre": e("Extended hours: pre-market", "Allow trades from 4:00 to 9:30 am New York time. Pre-market positions close before 9:30 am unless you let them carry into the open.", "On.", "Turn off to skip pre-market."),
  "stocks.extendedHours.post": e("Extended hours: after hours", "Allow trades from 4:00 to 8:00 pm New York time (to 5:00 pm after an early close). Positions close by 7:55 pm.", "On.", "Turn off to skip after hours."),
  "stocks.extendedHours.sizeMult": e("Extended hours: size", "How big a position is against the regular session. Thin books and wide spreads make extended hours riskier, so the default is half.", "0.5. Between 0.1 and 1.", "Change it in Settings, Stocks."),
  "stocks.extendedHours.maxSpreadPct": e("Extended hours: widest spread", "New entries are blocked when the gap between the buy and sell price is wider than this percent of the price. 0.05 is 0.05 percent, about 25 cents on a 500 dollar fund.", "0.05. Between 0.005 and 1.", "Change it in Settings, Stocks."),
  "stocks.extendedHours.quoteStaleSecs": e("Extended hours: quote age", "If no fresh quote arrived in this many seconds, nothing trades. The free feed shows only one exchange, which is quiet after 5:00 pm.", "30 seconds.", "Change it in Settings, Stocks."),
  "stocks.extendedHours.holdIntoAfterHours": e("Extended hours: hold into after hours", "Off: day positions opened in the regular session close before 4:00 pm. On: they may stay open until 7:55 pm. The daily swing strategy is the only thing ever held overnight.", "Off.", "Turn on in Settings, Stocks."),
  "stocks.extendedHours.convertPreToRegular": e("Extended hours: carry pre-market positions into the open", "Off: pre-market positions close before 9:30 am. On: they become regular session positions.", "Off.", "Turn on in Settings, Stocks."),
  "stocks.memory.enabled": e("Pattern memory: on or off", "Loads years of SPY and QQQ history from Alpaca's free data after hours, stores compact scenarios (what the market looked like and what came next) and compares the market now with them. Matching often finds noise; a weekly check on unseen days decides if it is used.", "On. Needs Alpaca keys.", "Turn off to stop the history download and the comparison."),
  "stocks.memory.vote": e("Pattern memory: strategies consult the vote", "Each stock lane asks the memory for a vote (boost, neutral, reduce size or skip). The vote is applied to paper trades only when a weekly check on the lane trades of replayed days, after costs, shows that it clearly helped. Otherwise it is shadow only and the dashboard says so.", "On.", "Turn off to ignore the vote completely."),
  "stocks.memory.retentionYears": e("Pattern memory: years of history", "How many years of one minute history and scenarios are kept. Older days are deleted.", "10. Between 1 and 15. Roughly 60 to 150 MB on disk for SPY and QQQ.", "Lower to use less disk."),
  "stocks.memory.k": e("Pattern memory: similar days used", "How many of the most similar past days are averaged for each answer.", "50. Between 10 and 200.", "Higher is steadier and less specific."),
};

export interface Row {
  section: string;
  path: string; // dotted path, array index replaced by "N" for META lookup
  display: string; // dotted path with real indexes
  value: unknown;
  meta?: Explain;
  suffix?: string;
}

export function flatten(cfg: Record<string, unknown>): Row[] {
  const rows: Row[] = [];
  const walk = (v: unknown, path: string[], metaPath: string[], section: string) => {
    if (Array.isArray(v) && v.length && typeof v[0] === "object") {
      v.forEach((item, i) => walk(item, [...path, String(i + 1)], metaPath, section));
    } else if (v && typeof v === "object" && !Array.isArray(v)) {
      for (const [k, x] of Object.entries(v as Record<string, unknown>)) walk(x, [...path, k], [...metaPath, k], section);
    } else {
      const mp = metaPath.join(".");
      const meta = META[mp];
      const idx = path.find((p) => /^\d+$/.test(p));
      rows.push({
        section,
        path: mp,
        display: path.join("."),
        value: v,
        meta: meta && idx ? { ...meta, label: `${meta.label} (step ${idx})` } : meta,
      });
    }
  };
  for (const [k, v] of Object.entries(cfg)) walk(v, [k], [k], k);
  return rows;
}
