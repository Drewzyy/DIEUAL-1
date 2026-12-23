import type { ChangeRow, EngineEvent, JournalRow, LearningSnapshot, PageStatus, UpdateCheck, XMonitorView, FollowView, FollowAccount, FollowSignal, FlowView, LaneFlow, CurriculumView } from "./types";
import { demoPositions } from "./chartDemo";

/**
 * Seeded DEMO data for screenshots (open the page with ?demo=1). None of it is real. Every screen that shows it
 * carries a DEMO label. The real app never uses this file's data: it only runs when ?demo=1 is in the address.
 */
const NOW = Date.now();
const min = 60_000;

function row(n: number, sym: string, pnl: number, reason: string, hold: number, curve: number, ratio: number, buyers: number, score: number, obs: string[], url: string): JournalRow {
  return {
    id: n, ts: NOW - (40 - n * 6) * min, positionId: n, lane: "momentum", tradeNo: n, symbol: sym, mint: `DEMO${n}`.padEnd(44, "x"),
    pnlSol: pnl, pnlPct: pnl * 1000, feesSol: 0.0056, grossSol: pnl + 0.0056, holdSeconds: hold, exitReason: reason, score, buyers, ratio, curveSol: curve,
    ageSeconds: 61, peakPct: 34, exitPct: 25, fillSeconds: 0.9, observations: obs, sourceUrl: url,
    headline: `Trade #${n}: ${pnl >= 0 ? "+" : ""}${pnl.toFixed(3)} SOL.`,
  };
}

const journal: JournalRow[] = [
  row(12, "MOONCAT", 0.012, "trailing-stop", 53, 4.2, 3.4, 9, 88.5, [
    "Exit fired at take profit 1, take profit 2 then the trailing stop; the peak was +34% and the last sell was at +25%, so the trailing stop gave back 9 points.",
    "Fees were 31% of the gross profit (0.0056 of 0.0176 SOL).",
    "Entered at curve 4.2 SOL; this lane's trades under 5 SOL are 2W/5L so far (counting this one).",
    "The buy filled 0.9 s after the pick, 1.20% above the quote.",
  ], "https://example.org/mooncat"),
  row(11, "PEPEX", -0.011, "hard-stop", 22, 4.8, 2.6, 7, 82.1, [
    "Exit fired at the hard stop; the peak was +3% and the last sell was at -16%.",
    "The price move alone made -0.005 SOL; fees of 0.0056 SOL took the result to -0.011 SOL.",
    "Entered at curve 4.8 SOL; this lane's trades under 5 SOL are 1W/5L so far (counting this one).",
  ], "https://x.com/pepex"),
  row(10, "GLOWB", 0.021, "take-profit-3", 71, 9.6, 4.1, 12, 93.4, [
    "Exit fired at take profit 1, take profit 2 then take profit 3; the peak was +71% and the last sell was at +60%.",
    "Fees were 21% of the gross profit (0.0056 of 0.0266 SOL).",
    "Entered at curve 9.6 SOL; this lane's trades 5 to 10 SOL are 5W/2L so far (counting this one).",
  ], "https://t.me/glowb"),
  row(9, "DOGGO", -0.012, "soft-stop", 38, 4.4, 2.2, 6, 80.3, [
    "Exit fired at the soft stop; the peak was +2% and the last sell was at -11%.",
    "Entered at curve 4.4 SOL; this lane's trades under 5 SOL are 1W/4L so far (counting this one).",
  ], "https://example.org/doggo"),
  row(8, "ZAPPY", 0.009, "max-hold", 300, 7.7, 3.0, 10, 86.0, [
    "Exit fired at take profit 1 then max hold; the peak was +26% and the last sell was at +12%.",
    "Fees were 38% of the gross profit (0.0056 of 0.0146 SOL).",
  ], ""),
];

const changes: ChangeRow[] = [
  {
    id: 3, ts: NOW - 20 * min, key: "entry.minBuySellRatio", label: "Buy/sell ratio needed to buy", before: 2, after: 2.4, status: "shadow",
    why: "Change buy/sell ratio needed to buy from 2 to 2.4 (the most allowed is 20% from the shipped value).",
    evidence: ["buy/sell ratio at entry, under 3: 11 trades, 27% won, average -0.006 SOL. All other trades: 19, 68% won, average +0.008 SOL."],
    result: "", startMs: NOW - 20 * min, mainStart: 30, target: 30, doneMs: 0,
  },
  {
    id: 2, ts: NOW - 300 * min, key: "entry.curveSolMin", label: "Lowest SOL in the curve to buy", before: 4, after: 4.8, status: "applied",
    why: "Change lowest sol in the curve to buy from 4 to 4.8 (the most allowed is 20% from the shipped value).",
    evidence: ["curve SOL at entry, under 5 SOL: 12 trades, 17% won, average -0.008 SOL. All other trades: 18, 72% won, average +0.009 SOL."],
    result: "The test lane won on both. Test lane: 12 trades, net +0.071 SOL, profit factor 3.10. Main lane: 30 trades, net +0.012 SOL, profit factor 1.08.",
    startMs: NOW - 600 * min, mainStart: 0, target: 30, doneMs: NOW - 300 * min,
  },
  {
    id: 1, ts: NOW - 900 * min, key: "exits.trailingStopPct", label: "Trailing stop (%)", before: 10, after: 8, status: "rejected",
    why: "Change trailing stop (%) from 10 to 8 (the most allowed is 20% from the shipped value).",
    evidence: ["Trailing stop exits: 11 trades gave back 15.1 points on average from the peak, 3.4 more than the 10% rule intends."],
    result: "The main lane did better. Test lane: 11 trades, net -0.004 SOL, profit factor 0.91. Main lane: 30 trades, net +0.006 SOL, profit factor 1.05.",
    startMs: NOW - 1200 * min, mainStart: 0, target: 30, doneMs: NOW - 900 * min,
  },
];

export const demoLearning: LearningSnapshot = {
  ts: NOW, enabled: true, liveMode: false, demo: true, closedTrades: 12, reviewEvery: 30, nextReviewIn: 18,
  journal, changes, shadow: changes[0],
  shadowProgress: { mainDone: 12, target: 30, shadow: { trades: 5, netSol: 0.018, wins: 3, profitFactor: 2.4 }, main: { trades: 12, netSol: 0.011, wins: 6, profitFactor: 1.3 } },
  lastReview: {
    ts: NOW - 20 * min, tradesReviewed: 30,
    result: {
      tradesReviewed: 30,
      findings: [{ text: "buy/sell ratio at entry, under 3: 11 trades, 27% won, average -0.006 SOL. All other trades: 19, 68% won, average +0.008 SOL." }],
      exitLines: ["Exit trailing stop: 11 trades, 64% won, average +0.004 SOL."],
      proposal: { label: "Buy/sell ratio needed to buy", before: 2, after: 2.4, why: "", evidence: [] },
      notes: [],
    },
  },
  memoryUrl: "obsidian://open?path=DEMO",
  crossLane: [{ id: 9, ts: NOW - 30 * min, kind: "cross-lane", text: "Coins entered with curve SOL at entry under 5 SOL lost money in every lane that bought them: breakout 6 trades, 17% won, average -0.004 SOL; early-crowd 7 trades, 29% won, average -0.002 SOL. An observation only, nothing was changed.", sourceUrl: "" }],
  rules: { vaultConnected: true, pending: null, applied: null, message: "" },
  lanes: [
    { lane: "early-crowd", closed: 34, wins: 15, netSol: 0.021, reviewEvery: 20, nextReviewIn: 6, reviews: 1, lastReview: { ts: NOW - 80 * min, tradesReviewed: 20, result: { findings: [{ text: "unique buyers at entry, under 8: 10 trades, 20% won, average -0.006 SOL. All other trades: 10, 70% won, average +0.009 SOL." }], notes: [] } }, tuned: [{ key: "earlyCrowd.minTraders", label: "Traders needed in the first minutes", kind: "entry", default: 21, value: 25, lo: 17, hi: 25, reason: "", evidence: [], changeId: 4 }], test: null, testProgress: null, gates: [{ lane: "early-crowd", gate: "earlyCrowd.maxDropFromPeakPct", label: "Largest drop from the peak to still buy (%)", n: 14, missedWinners: 3, dodgedLosers: 10, unknown: 1, meanSimPct: -5.2 }], watching: 2 },
    { lane: "breakout", closed: 23, wins: 11, netSol: -0.004, reviewEvery: 20, nextReviewIn: 17, reviews: 1, lastReview: { ts: NOW - 40 * min, tradesReviewed: 20, result: { findings: [], notes: ["Gate \"SOL in the curve needed\": 11 coin(s) turned down near it were followed for 15 minutes. 8 would have made money with this lane's exits after costs (missed winners), 3 would have lost (dodged losers)."] } }, tuned: [], test: { id: 6, ts: NOW - 40 * min, lane: "breakout", key: "breakout.minRealSol", label: "SOL in the curve needed", before: 20, after: 16, status: "shadow", why: "", evidence: [], result: "", startMs: NOW - 40 * min, mainStart: 20, target: 20, doneMs: 0 }, testProgress: { mainDone: 4, target: 20, shadow: { trades: 4, netSol: 0.006, wins: 3, profitFactor: 2.1 }, main: { trades: 3, netSol: -0.001, wins: 1, profitFactor: 0.7 } }, gates: [{ lane: "breakout", gate: "breakout.minRealSol", label: "SOL in the curve needed", n: 12, missedWinners: 8, dodgedLosers: 3, unknown: 1, meanSimPct: 6.4 }], watching: 1 },
    { lane: "grad-confirm", closed: 6, wins: 3, netSol: 0.011, reviewEvery: 20, nextReviewIn: 14, reviews: 0, lastReview: null, tuned: [], test: null, testProgress: null, gates: [], watching: 0 },
    { lane: "momentum", closed: 0, wins: 0, netSol: 0, reviewEvery: 30, nextReviewIn: 30, reviews: 0, lastReview: null, tuned: [], test: null, testProgress: null, gates: [], watching: 0 },
  ],
  efficiency: {
    fills: 12, avgPickToFillS: 1.1, failedBuys: 2, failedTxCostSol: 0.0021, feesSol: 0.067, grossProfitSol: 0.121, feeSharePct: 33,
    missed: 3,
    notes: [
      { id: 2, ts: NOW - 50 * min, kind: "missed", text: "Missed HOMER (score 99.0): blocked by curve holds 3.1 SOL (needs 4-40). Over the next 5 minutes (41 trades seen) the price ended +12% and peaked at +30%.", sourceUrl: "https://example.org/homer" },
      { id: 1, ts: NOW - 95 * min, kind: "missed", text: "Missed RUDOLPH (score 94.5): blocked by buy/sell 1.6 below 2. No price data was seen in the next 5 minutes, so what it did is unknown.", sourceUrl: "" },
    ],
  },
};

export function demoUpdate(): UpdateCheck {
  return {
    verdict: "update-available",
    message: "Update available. A newer build (9f8e7d6) is ready from 2026-11-28. (DEMO)",
    current: { version: "0.1.0", sha: "a1b2c3d", shortSha: "a1b2c3d", branch: "claude/trader-build-prompt-v2-9pmbsi", builtAt: 1795700000, builtAtText: "2026-11-27 (DEMO)" },
    latest: { sha: "9f8e7d6", shortSha: "9f8e7d6", url: "https://github.com/Drewzyy/DIEUAL-1/actions", kind: "build", title: "DEMO build", createdAt: "2026-11-28T09:00:00Z", createdUnix: 1795900000 },
    steps: [
      "Press Open download page. Sign in to GitHub if it asks.",
      "Scroll to Artifacts at the bottom and download claude-trader-windows. Unzip it.",
      "Close Claude Trader, then run the new setup file from the zip. Your settings and trade history stay.",
    ],
    demo: true,
  };
}

/** DEMO X Monitor view for screenshots. Every handle, number and post here is made up. */
export function demoXmon(): XMonitorView {
  const post = "https://x.com/alphacalls/status/1861500000000000001";
  return {
    ts: NOW, enabled: true, paused: false, mode: "ready", state: "working",
    statusLine: "Checked 34 accounts this hour, 2 rising",
    thesisLine: "1 narrative trending: Same post (3 coins)",
    extAlive: true, extConnected: true, extReader: "running", extRunning: true, extEnabled: true, extLoopError: "", extLastCheckinMs: Date.now(), loggedIn: true, pausedReason: "", pausedUntilMs: 0, loadsLastHour: 71, maxPerHour: 120,
    jobs: { queued: 1, running: 1, done: 48, failed: 3, stale: 2 },
    checkedHour: 34,
    rising: [
      { handle: "moonbearsol", name: "Moon Bear", url: "https://x.com/moonbearsol", followers: 8431, gain: 2100, gainPct: 33.2, minutes: 38, why: "up 33% in 38 minutes", symbol: "MOONB" },
      { handle: "glowbear_x", name: "Glow Bear", url: "https://x.com/glowbear_x", followers: 3120, gain: 0, gainPct: 0, minutes: 0, why: "about 1,560 followers a day", symbol: "GLOWB" },
    ],
    latest: [
      { ts: NOW - 40_000, mint: "DEMO1", symbol: "MOONB", kind: "profile", handle: "moonbearsol", url: "https://x.com/moonbearsol", linkLabel: "X profile", status: "ready", score: 72.4, points: 11, reason: "", flags: ["6 smart follower(s) (@cobie_fan_acc, @solana_whale_x, @degen_daily)"], blocks: [], rank: 0, clones: 0 },
      { ts: NOW - 95_000, mint: "DEMO2", symbol: "COPY2", kind: "status", handle: "alphacalls", url: post, linkLabel: "X post", status: "blocked", score: 61.0, points: 0, reason: "Copy #6 of 7 coins linking the same post.", flags: [], blocks: ["Copy #6 of 7 coins linking the same post. Only the first 5 count."], rank: 6, clones: 7 },
      { ts: NOW - 150_000, mint: "DEMO3", symbol: "PEPEX", kind: "profile", handle: "pepex", url: "https://x.com/pepex", linkLabel: "X profile", status: "blocked", score: 0, points: 0, reason: "This X account used to be @pepe_old (same account id). It was renamed.", flags: [], blocks: ["This X account used to be @pepe_old (same account id). It was renamed."], rank: 0, clones: 0 },
      { ts: NOW - 210_000, mint: "DEMO4", symbol: "GLOWB", kind: "community", handle: "", url: "https://x.com/i/communities/1861700000000000007", linkLabel: "X community", status: "unknown", score: 0, points: 0, reason: "X data is not ready yet (the page is waiting its turn).", flags: [], blocks: [], rank: 1, clones: 1 },
    ],
    stories: [
      { mint: "DEMO1", symbol: "MOONB", name: "Moon Bear", ts: NOW - 40_000, kind: "profile", url: "https://x.com/moonbearsol", handle: "moonbearsol", author: "moonbearsol", text: "gm bears. building in public, no promises. $MOONB", reach: 8431, views: 9800, tweetAgeMin: null, rank: 0, clones: 0, cluster: "author:moonbearsol" },
      { mint: "DEMO5", symbol: "COPY1", name: "Moon Bear 1", ts: NOW - 300_000, kind: "status", url: post, handle: "alphacalls", author: "alphacalls", text: "New one to watch: $MOONB, the bear that went to the moon. CA below.", reach: 182000, views: 215000, tweetAgeMin: 25, rank: 1, clones: 3, cluster: "tweet:1861500000000000001" },
      { mint: "DEMO6", symbol: "COPY2", name: "Moon Bear 2", ts: NOW - 240_000, kind: "status", url: post, handle: "alphacalls", author: "alphacalls", text: "New one to watch: $MOONB, the bear that went to the moon. CA below.", reach: 182000, views: 215000, tweetAgeMin: 29, rank: 2, clones: 3, cluster: "tweet:1861500000000000001" },
    ],
    narratives: [
      { key: "tweet:1861500000000000001", label: "Same post", kind: "post", url: post, count: 3, symbols: ["COPY1", "COPY2", "COPY3"], firstMs: NOW - 300_000, lastMs: NOW - 120_000, text: "New one to watch: $MOONB, the bear that went to the moon. CA below." },
    ],
    follow: demoFollow(),
    demo: true,
  };
}

/** DEMO followed accounts. Every handle, coin, post and number here is made up. */
export function demoFollow(): FollowView {
  const acct = (o: Partial<FollowAccount>): FollowAccount => ({ handle: "", addedMs: NOW - 3 * 86_400_000, source: "user", muted: false, mutedAuto: false, mutedMs: 0, muteNote: "", lastPollMs: NOW - 4 * 60_000, lastOkMs: NOW - 4 * 60_000, lastError: "", postsSeen: 40, signals: 0, skipped: 0, untracked: 0, judged: 0, hits: 0, misses: 0, flats: 0, hitRatePct: 0, avgEndPct: 0, lastSignalMs: 0, points: 3, verdict: "", ...o });
  const sig = (o: Partial<FollowSignal>): FollowSignal => ({ id: 1, ts: NOW, handle: "", postId: "1", postUrl: "", postText: "", postMs: NOW, kind: "ticker", mint: "", symbol: "", theme: "", state: "open", skipReason: "", price0: 2e-8, mcap0: 34, preRisePct: 8, points: 3, outcome: "", peakPct: 0, lowPct: 0, endPct: 0, resolvedMs: 0, tradeId: 0, ...o });
  return {
    enabled: true, discover: true, sharePct: 40, minPollMins: 10, maxAccounts: 30, pagesHour: 18, pagesBudget: 48, muted: 1,
    accounts: [
      acct({ handle: "demo_alpha", signals: 14, judged: 12, hits: 7, misses: 2, flats: 3, hitRatePct: 58.3, avgEndPct: 21, points: 6, verdict: "7 of 12 judged signals went up 50% (58%), average +21% after 30 minutes. A good record: the top boost." }),
      acct({ handle: "demo_beta", signals: 4, judged: 3, hits: 1, misses: 1, flats: 1, hitRatePct: 33.3, avgEndPct: -4, points: 3, verdict: "1 of 3 judged signals went up 50% (33%), average -4% after 30 minutes. Too few to say (10 needed for a rating)." }),
      acct({ handle: "demo_gamma", source: "auto", signals: 17, judged: 16, hits: 3, misses: 9, flats: 4, hitRatePct: 18.8, avgEndPct: -31, muted: true, mutedAuto: true, mutedMs: NOW - 3_600_000, muteNote: "Only 3 of 16 judged signals (19%) went up 50% within 30 minutes, below the 30% line. Press Unmute to bring it back.", points: 0, verdict: "Muted automatically." }),
    ],
    signals: [
      sig({ id: 4, handle: "demo_alpha", symbol: "MOONB", mint: "DEMO1", postUrl: "https://x.com/demo_alpha/status/1900000000000000004", postText: "$MOONB is the one I keep coming back to. Bear season on pump.fun.", postMs: NOW - 4 * 60_000, ts: NOW - 3 * 60_000, points: 6, tradeId: 12 }),
      sig({ id: 3, handle: "demo_beta", kind: "theme", theme: "cyber", symbol: "CYBR", mint: "DEMO7", postUrl: "https://x.com/demo_beta/status/1900000000000000003", postText: "Cyber security is the meta right now, watch the runner.", postMs: NOW - 9 * 60_000, ts: NOW - 8 * 60_000, points: 1.5 }),
      sig({ id: 2, handle: "demo_alpha", symbol: "GLOWB", mint: "DEMO3", postUrl: "https://x.com/demo_alpha/status/1900000000000000002", postText: "$GLOWB just ran 90% before this post, careful.", postMs: NOW - 14 * 60_000, ts: NOW - 13 * 60_000, points: 0, skipReason: "the coin already rose 90% in the 5 minutes before the post (limit 50%): likely exit liquidity", preRisePct: 90 }),
      sig({ id: 1, handle: "demo_alpha", symbol: "PEPEX", mint: "DEMO4", postUrl: "https://x.com/demo_alpha/status/1900000000000000001", postText: "$PEPEX early.", postMs: NOW - 52 * 60_000, ts: NOW - 51 * 60_000, state: "judged", outcome: "hit", peakPct: 88, lowPct: -6, endPct: 41, resolvedMs: NOW - 20 * 60_000 }),
    ],
    suggestions: [
      { handle: "demo_delta", coins: 5, winners: 3, reason: "3 of the 5 coins that linked @demo_delta's posts reached 50 SOL in the curve, from 3 different posts.", posts: [{ url: "https://x.com/demo_delta/status/1899000000000000001", symbol: "ROCKT", peakSol: 82 }, { url: "https://x.com/demo_delta/status/1899000000000000002", symbol: "SUNNY", peakSol: 61 }] },
    ],
    demo: true,
  };
}

/** DEMO learning stage. Every number is made up. */
export function demoCurriculum(): CurriculumView {
  const learn = [0, 0, 41, 118, 176, 214, 238, 251, 263, 270, 262, 281, 276, 284];
  return {
    ts: NOW, enabled: true, active: true, strictness: 0.45, startStrictness: 0.3, tradesCollected: 2474, tradesToday: 211, capPerHour: 12, lastHour: 9, explorerPnlSol: -1.284, explorerWinPct: 41,
    modelN: 2474, auc: 0.63, filterOn: true, refits: 18, nextRefitIn: 74,
    top: [
      { label: "buyers while watched", up: true, strength: 0.9, text: "Trades with higher buyers while watched win more often: about 47% above 14, 33% below." },
      { label: "trading speed", up: true, strength: 0.7, text: "Trades with higher trading speed win more often: about 45% above 6, 35% below." },
      { label: "biggest holder share", up: false, strength: 0.6, text: "Trades with higher biggest holder share win less often: about 31% above 9%, 44% below." },
    ],
    nextStep: "The next check of the model comes after 74 more closed trades.",
    lastRefit: { ts: NOW - 3_600_000, rows: 2400, train: 1800, holdout: 600, auc: 0.63, baseWinPct: 39.5, holdoutMeanPct: -3.1, gainNowPct: 1.9, gainNowLowPct: 0.4, gainNextPct: 2.3, gainNextLowPct: 0.6, decision: "tighten", text: "Refit on 2400 stored trades (1800 to train, 600 newest held out). Holdout AUC 0.63. Win rate 40%. On 600 newer coins the model never saw, filtering at strictness 0.45 improved the average return by +2.3 points (95% range starts at +0.6), so the dial tightens one step." },
    perDay: learn.map((n, i) => ({ day: `Day ${i + 1}`, learning: n, main: i % 5 === 0 ? 1 : 0 })),
    changes: [
      { id: 3, ts: NOW - 3_600_000, kind: "strictness", before: 0.4, after: 0.45, why: "The holdout shows filtering helps, so the dial tightens one step.", status: "applied" },
      { id: 2, ts: NOW - 9 * 3_600_000, kind: "strictness", before: 0.35, after: 0.4, why: "The holdout shows filtering helps, so the dial tightens one step.", status: "applied" },
    ],
    settings: { startStrictness: 0.3, refitEvery: 100, looseFactor: 0.6, capPerHour: 12, looseBounds: "", explorerSizeSol: 0.1 },
    demo: true,
  };
}

/** DEMO trades per day and why no trade. Every number is made up. */
export function demoFlow(): FlowView {
  const l = (lane: string, name: string, o: Partial<LaneFlow>): LaneFlow => ({ lane, name, on: true, offReason: "", trades24h: 0, trades6h: 0, lastTradeMs: 0, turnedDown: 0, blockers: [], explore: [], ...o });
  return {
    ts: NOW, total24h: 17, target: 30, exploreEnabled: true, exploreIdleHours: 6, exploreStepPct: 5, minViableSol: 0.053, demo: true,
    lanes: [
      l("momentum", "Momentum", { trades24h: 6, trades6h: 2, lastTradeMs: NOW - 40 * 60_000, turnedDown: 410, blockers: [{ gate: "Buyers # (needs #)", count: 240 }, { gate: "Score under the bar", count: 120 }, { gate: "Curve holds # SOL (needs #-#)", count: 50 }] }),
      l("grad-confirm", "Graduation confirm", { trades24h: 4, trades6h: 1, lastTradeMs: NOW - 2 * 3_600_000, turnedDown: 96, blockers: [{ gate: "Progress #% (needs #%)", count: 70 }, { gate: "Scam Shield: top holder #%", count: 14 }] }),
      l("attention-early", "Attention early", { trades24h: 5, trades6h: 3, lastTradeMs: NOW - 25 * 60_000, turnedDown: 61, blockers: [{ gate: "Unique buyers # (needs #)", count: 38 }, { gate: "X score # not above the bar #", count: 17 }] }),
      l("x-thesis", "X thesis (followed accounts)", { trades24h: 2, trades6h: 1, lastTradeMs: NOW - 3_000_000, turnedDown: 5, blockers: [{ gate: "Waiting for a #% pullback (now #%, +#% since the post # s ago)", count: 3 }, { gate: "Exit-liquidity guard: the coin rose #% before the post", count: 2 }] }),
      l("meta-beta", "Meta beta", { trades24h: 0, trades6h: 0, turnedDown: 33, blockers: [{ gate: "Not an active meta", count: 21 }, { gate: "Buyers # (needs #)", count: 12 }], explore: [{ id: 41, ts: NOW - 3_600_000, key: "metaBeta.minBuyers", label: "Buyers needed in the window", before: 6, after: 5 }] }),
      l("quick-scalp", "Quick scalp", { trades24h: 0, trades6h: 0, on: false, offReason: "Paused: losing" }),
    ],
  };
}

/** DEMO extension link. ?ext= connected | ok | offline | unpaired (default) | updated | reload | reloading. */
export function demoExtension(mode: string | null): EngineEvent {
  const base = { type: "extension" as const, ts: NOW, paired: true, connected: true, lastSeenMs: Date.now(), version: "0.1.42", diskVersion: "0.1.42", appVersion: "0.1.42", heartbeatMs: Date.now() - 3000, link: "ok" as const, updatedTo: "", updatedAt: 0, pagesTs: Date.now() - 5000, pages: [] as PageStatus[] };
  const mixed: PageStatus[] = [
    { id: "pump-home", label: "pump.fun home", state: "open", url: "https://pump.fun/" },
    { id: "x", label: "x.com (logged in, for the X Monitor)", state: "loggedout", url: "https://x.com/home" },
    { id: "dex-MOONCAT", label: "Dexscreener chart: MOONCAT", state: "missing", url: "https://dexscreener.com/solana/DEMO" },
  ];
  const allOpen = mixed.map((p) => ({ ...p, state: "open" as const }));
  switch (mode) {
    case "connected":
      return { ...base, pages: mixed };
    case "ok":
      return { ...base, pages: allOpen };
    case "offline":
      return { ...base, connected: false, heartbeatMs: Date.now() - 95_000, pages: allOpen };
    case "updated":
      return { ...base, pages: allOpen, updatedTo: "0.1.42", updatedAt: Date.now() - 20_000 };
    case "reloading":
      return { ...base, version: "0.1.41", link: "reloading", pages: allOpen };
    case "reload":
      return { ...base, version: "0.1.41", link: "manual", pages: allOpen };
    default:
      return { type: "extension", ts: NOW, paired: false, connected: false, lastSeenMs: 0, version: "", diskVersion: "0.1.42", appVersion: "0.1.42", heartbeatMs: 0, link: "ok", updatedTo: "", updatedAt: 0, pages: [], pagesTs: 0 };
  }
}

export function demoEvents(): EngineEvent[] {
  const ev: EngineEvent[] = [demoExtension(typeof window !== "undefined" ? new URLSearchParams(window.location.search).get("ext") : null)];
  ev.push(demoStocks());
  // made up SOL balance and price so the top bar can show a combined total
  ev.push({ type: "stats", ts: NOW, balanceSol: 10, bankrollSol: 10, solUsd: 150, replay: false, lanes: [] } as EngineEvent);
  const coins: [string, string, string, string, string][] = [
    ["MOONCAT", "Moon Cat", "https://example.org/mooncat", "https://x.com/mooncat", "https://t.me/mooncat"],
    ["PEPEX", "Pepe X", "", "https://x.com/pepex", ""],
    ["GLOWB", "Glow Bear", "", "", "https://t.me/glowb"],
    ["NOLINK", "No Link Coin", "", "", ""],
  ];
  coins.forEach(([sym, name, web, x, tg], i) => {
    const mint = `DEMO${i + 20}`.padEnd(44, "y");
    const ts = NOW - (i + 1) * 40_000;
    ev.push({ type: "token", ts, mint, symbol: sym, name, creator: "creator", mcapSol: 30 });
    if (web || x || tg) ev.push({ type: "links", mint, website: web, twitter: x, telegram: tg });
    ev.push({ type: "verdict", ts: ts + 5000, mint, symbol: sym, stage: "chain", outcome: "pass", reason: "", detail: "11 checks done, none blocked.", verdict: "LOW_SIGNAL", evidence: [] });
    ev.push({ type: "activity", ts: ts + 1000, agent: "scam-shield", text: `DEMO: ${name} handed to Scam Shield`, mint, sourceUrl: web || x || tg || null });
  });
  ev.push({ type: "skipped", executor: "paper", checks: [
    { name: "Honeypot sell test", why: "Needs a real wallet that holds the coin and a real sell. Paper cannot do this, so it is skipped. Live mode will run it before every buy." },
    { name: "Real transaction errors", why: "Paper imitates failed and slow trades with random chances. Real ones can fail for other reasons." },
    { name: "Other buyers racing you", why: "In paper your buy does not move the price for anyone else and nobody beats you to a fill." },
  ] });
  ev.push({ type: "learning", ...demoLearning });
  ev.push({ type: "positions", ts: NOW, positions: demoPositions(NOW) });
  ev.push({ type: "x-monitor", ...demoXmon() });
  ev.push({ type: "flow", ...demoFlow() });
  ev.push({ type: "curriculum", ...demoCurriculum() });
  ev.push({ type: "status", agent: "x-monitor", color: "green", line: "Checked 34 accounts this hour, 2 rising" });
  ev.push({ type: "status", agent: "thesis-finder", color: "green", line: "1 narrative trending: Same post (3 coins)" });
  // ?nodata=1 shows the "no buy/sell data" warning, otherwise a healthy feed. Both are DEMO numbers.
  const nodata = typeof window !== "undefined" && new URLSearchParams(window.location.search).get("nodata") === "1";
  ev.push(nodata
    ? { type: "status", agent: "memecoin-monitor", color: "red", line: "No buy/sell data arriving: every coin scores 0" }
    : { type: "status", agent: "memecoin-monitor", color: "green", line: "Live. 142 trades/min on 6 coins" });
  ev.push(nodata
    ? { type: "feed-health", ts: NOW, coinsConnected: true, tradesConnected: true, watched: 6, subsActive: 0, tradesLastMin: 0, tradesTotal: 0, lastTradeMs: 0, lastError: "DEMO: the node answered that this subscription is not allowed on the plan", warn: "No buy/sell data is arriving, so every coin scores 0.", rugRequests: 40, rugFailures: 17 }
    : { type: "feed-health", ts: NOW, coinsConnected: true, tradesConnected: true, watched: 6, subsActive: 6, tradesLastMin: 142, tradesTotal: 5310, lastTradeMs: NOW - 2000, lastError: "", warn: "", rugRequests: 40, rugFailures: 17 });
  ev.push({
    type: "funnel", ts: NOW, demo: true, seen: 321, blocked: 292, inProgress: 3, scored: 26, scoredNoTrades: 9, bestScore: 91, bestSymbol: "MOONCAT", minScore: 80,
    blockedReasons: [
      { reason: "UNDECIDED_RUGCHECK", count: 31 }, { reason: "RUGCHECK_DANGER", count: 80 }, { reason: "CREATOR_HOLDING", count: 49 },
      { reason: "NO_IMAGE", count: 42 }, { reason: "METADATA_MISSING", count: 13 }, { reason: "DEV_SNIPE", count: 5 },
    ],
    bestBlockedBy: [{ reason: "Not enough SOL in the curve", count: 5 }, { reason: "Too few buyers in the last 30 s", count: 3 }, { reason: "Buy/sell ratio too low", count: 2 }],
    picked: 1, bought: 1, rugFallbackPassed: 12, rugFallbackBlocked: 6,
  });
  // Strategy Lab and the live lane leaderboard: DEMO numbers only.
  const bd = (trades: number, wins: number, net: number, lo: number | null, hi: number | null, pf: number | null, dd: number, verdict: "promising" | "losing" | "unclear" | "not-enough", verdictText: string) => ({
    trades, wins, winRatePct: trades ? (wins / trades) * 100 : 0, netPnlSol: net, avgPnlSol: trades ? net / trades : 0, meanRetPct: trades ? (net / trades / 0.1) * 100 : 0,
    ciLowPct: lo, ciHighPct: hi, profitFactor: pf, maxDrawdownSol: dd, verdict, verdictText,
  });
  const NE = "Not enough trades";
  const labLanes = [
    { lane: "momentum", name: "Momentum (baseline) (DEMO)", b: bd(41, 15, -0.212, -9.8, 1.2, 0.71, 0.33, "losing", "Losing"), s: bd(39, 13, -0.301, -11.0, -0.4, 0.6, 0.41, "losing", "Losing") },
    { lane: "dip-40pct", name: "Dip variant (DEMO)", b: bd(12, 5, 0.034, null, null, 1.1, 0.09, "not-enough", NE), s: bd(12, 4, -0.01, null, null, 0.97, 0.1, "not-enough", NE) },
    { lane: "deep-sprint", name: "Deep sprint (DEMO)", b: bd(7, 3, -0.05, null, null, 0.8, 0.07, "not-enough", NE), s: bd(7, 2, -0.08, null, null, 0.7, 0.09, "not-enough", NE) },
    { lane: "grad-confirm", name: "Graduation confirm (DEMO)", b: bd(34, 19, 0.388, 0.6, 19.4, 1.62, 0.18, "promising", "Promising (CI above 0)"), s: bd(33, 17, 0.221, -2.1, 15.0, 1.31, 0.22, "unclear", "Unclear (CI includes 0)") },
    { lane: "early-crowd", name: "Early crowd (DEMO)", b: bd(52, 18, -0.41, -14.2, -0.9, 0.62, 0.55, "losing", "Losing"), s: bd(50, 16, -0.52, -15.9, -2.0, 0.55, 0.61, "losing", "Losing") },
    { lane: "breakout", name: "Breakout (DEMO)", b: bd(63, 27, 0.051, -3.4, 4.9, 1.04, 0.29, "unclear", "Unclear (CI includes 0)"), s: bd(61, 24, -0.12, -5.1, 2.8, 0.9, 0.35, "unclear", "Unclear (CI includes 0)") },
    { lane: "second-wave", name: "Second wave (DEMO)", b: bd(22, 9, -0.07, null, null, 0.88, 0.14, "not-enough", NE), s: bd(21, 8, -0.11, null, null, 0.8, 0.16, "not-enough", NE) },
    { lane: "sweep-reclaim", name: "Sweep and reclaim (DEMO)", b: bd(0, 0, 0, null, null, 0, 0, "not-enough", NE), s: bd(0, 0, 0, null, null, 0, 0, "not-enough", NE) },
    { lane: "bos-fvg", name: "Break and gap (DEMO)", b: bd(3, 1, -0.02, null, null, 0.7, 0.03, "not-enough", NE), s: bd(3, 1, -0.03, null, null, 0.6, 0.03, "not-enough", NE) },
    { lane: "proof-momentum", name: "Momentum after proof (DEMO)", b: bd(9, 4, 0.02, null, null, 1.1, 0.06, "not-enough", NE), s: bd(9, 3, -0.01, null, null, 0.95, 0.07, "not-enough", NE) },
    { lane: "dip-reclaim", name: "Dip reclaim (DEMO)", b: bd(5, 2, -0.01, null, null, 0.9, 0.05, "not-enough", NE), s: bd(5, 2, -0.02, null, null, 0.8, 0.05, "not-enough", NE) },
    { lane: "attention-early", name: "Attention early (DEMO)", b: bd(0, 0, 0, null, null, 0, 0, "not-enough", NE), s: bd(0, 0, 0, null, null, 0, 0, "not-enough", NE) },
    { lane: "attention-early-clean", name: "Attention early, clean (DEMO)", b: bd(0, 0, 0, null, null, 0, 0, "not-enough", NE), s: bd(0, 0, 0, null, null, 0, 0, "not-enough", NE) },
    { lane: "quick-scalp", name: "Quick scalp (DEMO)", b: bd(48, 24, -0.18, -6.0, 1.0, 0.82, 0.21, "unclear", "Unclear (CI includes 0)"), s: bd(46, 20, -0.31, -8.2, 0.4, 0.7, 0.26, "unclear", "Unclear (CI includes 0)") },
    { lane: "setuh-dip", name: "Community dip (Setuh) (DEMO)", b: bd(0, 0, 0, null, null, 0, 0, "not-enough", NE), s: bd(0, 0, 0, null, null, 0, 0, "not-enough", NE) },
    { lane: "monty-dip-entry", name: "Pullback entry (Monty) (DEMO)", b: bd(6, 3, 0.01, null, null, 1.2, 0.04, "not-enough", NE), s: bd(6, 2, -0.01, null, null, 0.9, 0.05, "not-enough", NE) },
    { lane: "monty-dip-entry-3x", name: "Pullback entry, initials at 3x (DEMO)", b: bd(6, 3, 0.02, null, null, 1.3, 0.04, "not-enough", NE), s: bd(6, 2, -0.01, null, null, 0.9, 0.05, "not-enough", NE) },
    { lane: "meta-beta", name: "Meta beta (DEMO)", b: bd(0, 0, 0, null, null, 0, 0, "not-enough", NE), s: bd(0, 0, 0, null, null, 0, 0, "not-enough", NE) },
    { lane: "meta-runner-dip", name: "Meta runner dip (DEMO)", b: bd(0, 0, 0, null, null, 0, 0, "not-enough", NE), s: bd(0, 0, 0, null, null, 0, 0, "not-enough", NE) },
    { lane: "setuh-preset-momentum", name: "Momentum, Setuh preset (DEMO)", b: bd(9, 3, -0.02, null, null, 0.9, 0.06, "not-enough", NE), s: bd(9, 3, -0.04, null, null, 0.8, 0.07, "not-enough", NE) },
    { lane: "tjr-preset-momentum", name: "Momentum, TJR and Insentos preset (DEMO)", b: bd(14, 5, 0.01, null, null, 1.05, 0.08, "not-enough", NE), s: bd(14, 4, -0.02, null, null, 0.95, 0.09, "not-enough", NE) },
  ];
  const demoOpts = (lane: string) => {
    const dip = ["setuh-dip", "monty-dip-entry", "monty-dip-entry-3x", "dip-reclaim", "meta-runner-dip"].includes(lane);
    const slow = ["grad-confirm", "deep-sprint", "meta-beta", "meta-runner-dip"].includes(lane);
    const preset = lane === "setuh-preset-momentum" ? "setuh" : lane === "tjr-preset-momentum" ? "tjr" : "none";
    return lane === "momentum" || lane === "dip-40pct" || lane === "deep-sprint" ? null : { requireStructure: dip, recheck: slow, preset };
  };
  ev.push({
    type: "lab", running: false, cancelled: false, startedMs: NOW - 90_000, finishedMs: NOW - 10_000, progressPct: 100, stage: "done", error: "",
    daysAsked: 0, range: "DEMO data, 2026-11-21 to 2026-11-28", files: 8, launches: 41210, coinsWithTrades: 18842, gaps: 3, minTrades: 30, buyFailPct: 10, sellFailPct: 15,
    lanes: labLanes.map((l) => ({ lane: l.lane, name: l.name, delayMs: 1000, board: l.b, slowDelayMs: 2500, slow: l.s, coins: 18842, rejected: 18000, skippedGap: 4, skippedOther: 1, failedBuys: 3, driftSignals: l.b.trades, drift1sPct: 1.8, drift25sPct: 4.1, holdoutOk: l.lane === "grad-confirm", holdoutNote: l.lane === "grad-confirm" ? "held up (DEMO)" : "not tested (DEMO)" })),
    scoreCheck: { coins: 18842, silentCoins: 14100, medianTrades: 2, medianWallets: 2, meanScore: 31, p90Score: 52, maxScore: 94, minScore: 0, reachBarPct: 0.4, parts: [9.1, 4.2, 6.3, 5.0, 6.4], partNames: ["Buy/sell ratio", "Buyers", "Price change", "Volume slope", "Wallets"], blockers: [{ label: "Too few buyers in the last 30 s (DEMO)", count: 9120 }], coinsWith5Buyers: 1900 },
    signalCard: { builtMs: NOW - 10_000, windowMins: 15, minJudged: 20, coins: 5120, all: { n: 5120, missedWinners: 610, dodgedLosers: 3900, unknown: 610, meanPct: -21.4 }, note: "Each coin is followed for 15 minutes after the signal was logged, as if bought at that price and sold at the end, minus 3% costs. DEMO numbers. Observations only: nothing is changed by this table.", rows: [
      { signal: "volume_vs_mcap", name: "Volume against market cap", measured: 5120, flagged: { n: 4300, missedWinners: 480, dodgedLosers: 3300, unknown: 520, meanPct: -22.0 }, blocked: { n: 0, missedWinners: 0, dodgedLosers: 0, unknown: 0, meanPct: 0 }, verdict: "No clear effect (-22.0% against -21.4% for all coins)" },
      { signal: "holder_similarity", name: "Holder balance similarity", measured: 212, flagged: { n: 31, missedWinners: 2, dodgedLosers: 26, unknown: 3, meanPct: -48.0 }, blocked: { n: 24, missedWinners: 1, dodgedLosers: 21, unknown: 2, meanPct: -52.0 }, verdict: "Looks useful: the blocked coins did worse than average (-52.0% against -21.4%)" },
      { signal: "funding_cluster", name: "Funding time cluster", measured: 190, flagged: { n: 12, missedWinners: 1, dodgedLosers: 10, unknown: 1, meanPct: -40.0 }, blocked: { n: 6, missedWinners: 0, dodgedLosers: 5, unknown: 1, meanPct: -44.0 }, verdict: "Not enough followed coins yet (5 of 20)" },
      { signal: "one_way_launch", name: "One-way launch candle", measured: 5120, flagged: { n: 340, missedWinners: 70, dodgedLosers: 240, unknown: 30, meanPct: -9.0 }, blocked: { n: 250, missedWinners: 61, dodgedLosers: 160, unknown: 29, meanPct: 4.5 }, verdict: "May cost money: the blocked coins did better than average (+4.5% against -21.4%)" },
      { signal: "botted_chart", name: "Botted chart", measured: 1900, flagged: { n: 220, missedWinners: 12, dodgedLosers: 190, unknown: 18, meanPct: -35.0 }, blocked: { n: 40, missedWinners: 1, dodgedLosers: 36, unknown: 3, meanPct: -41.0 }, verdict: "Looks useful: the blocked coins did worse than average (-41.0% against -21.4%)" },
      { signal: "concentration", name: "Holder concentration", measured: 5090, flagged: { n: 2100, missedWinners: 210, dodgedLosers: 1700, unknown: 190, meanPct: -24.0 }, blocked: { n: 900, missedWinners: 70, dodgedLosers: 760, unknown: 70, meanPct: -25.0 }, verdict: "No clear effect (-25.0% against -21.4% for all coins)" },
      { signal: "fees_paid", name: "Fees paid", measured: 5120, flagged: { n: 4800, missedWinners: 540, dodgedLosers: 3700, unknown: 560, meanPct: -21.0 }, blocked: { n: 15, missedWinners: 4, dodgedLosers: 9, unknown: 2, meanPct: -6.0 }, verdict: "Not enough followed coins yet (13 of 20)" },
    ] },
    exitCompare: { lane: "breakout", name: "Breakout (DEMO)", note: "Same entries, same fills, three ways out, all with a -30% stop. DEMO numbers.", rows: [
      { label: "50% at 2x, then a 25% trail", trades: 61, winRatePct: 41, meanRetPct: 3.1, expectancySol: 0.0031, totalPnlSol: 0.19, ciLowPct: -4.2, ciHighPct: 10.4, bigWinners: 5, tailCapturePct: 38 },
      { label: "25% each at 2x, 3x, 5x, 10x (-30% stop)", trades: 61, winRatePct: 38, meanRetPct: 1.2, expectancySol: 0.0012, totalPnlSol: 0.07, ciLowPct: -6.0, ciHighPct: 8.1, bigWinners: 5, tailCapturePct: 55 },
      { label: "No partials, 25% trail", trades: 61, winRatePct: 33, meanRetPct: 4.0, expectancySol: 0.004, totalPnlSol: 0.24, ciLowPct: -7.5, ciHighPct: 15.0, bigWinners: 5, tailCapturePct: 31 },
    ] },
    exitSweep: { lane: "breakout", name: "Breakout (DEMO)", trades: 84, tests: 378, alpha: 0.05, baseline: { trailPct: 25, hardPct: -12, timeMin: 10 }, baselineMeanRetPct: 1.4, baselineExpectancySol: 0.0014, survivors: 3, status: "suggested", note: "DEMO numbers.", builtMs: NOW - 5_000,
      suggested: { trailPct: 20, hardPct: -15, timeMin: 5, trades: 84, winRatePct: 38, meanRetPct: 5.1, expectancySol: 0.0051, diffPct: 3.7, pRaw: 0.00002, pHolm: 0.0076, holdoutDiffPct: 2.4, survives: true },
      rows: [
        { trailPct: 20, hardPct: -15, timeMin: 5, trades: 84, winRatePct: 38, meanRetPct: 5.1, expectancySol: 0.0051, diffPct: 3.7, pRaw: 0.00002, pHolm: 0.0076, holdoutDiffPct: 2.4, survives: true },
        { trailPct: 15, hardPct: -15, timeMin: 5, trades: 84, winRatePct: 36, meanRetPct: 4.4, expectancySol: 0.0044, diffPct: 3.0, pRaw: 0.0004, pHolm: 0.15, holdoutDiffPct: 1.1, survives: false },
        { trailPct: 40, hardPct: -30, timeMin: 30, trades: 84, winRatePct: 31, meanRetPct: -2.2, expectancySol: -0.0022, diffPct: -3.6, pRaw: 0.97, pHolm: 1, holdoutDiffPct: -1.9, survives: false },
      ] },
    limits: "Backtests skip the checks that need the network (RugCheck, X, the funder chain, holders, metadata), so the real bot would take fewer of these trades. Treat every number here as an upper bound.",
  });
  // Strategy allocator: DEMO weights per lane, shown for the Cold mode the market demo is in
  const modeRow = (mode: string, weight: number, status: string, reason: string, trades: number) => ({ mode, weight, status, reason, trades });
  const demoAlloc = (name: string, lane: string, weight: number, status: string, reason: string, trades: number, lo: number | null, hi: number | null, byMode: ReturnType<typeof modeRow>[], sharedWith: string[] = []) => ({
    lane, name, weight, sizeSol: weight <= 0 ? 0 : Math.max(0.053, 0.1 * weight), maxOpen: weight <= 0 ? 0 : Math.max(1, Math.round(3 * weight)), status, reason, trades, ciLowPct: lo, ciHighPct: hi, byMode, sharedWith,
  });
  const allocRows = [
    demoAlloc("Graduation confirm (DEMO)", "grad-confirm", 0.62, "exploring", "Exploring in cold mode: 9 of 30 trades", 34, 0.6, 19.4, [modeRow("hot", 1, "winning", "Winning in hot mode: CI above 0 (+1.4% or better per trade)", 14), modeRow("normal", 1, "winning", "Winning in normal mode: CI above 0 (+0.9% or better per trade)", 11), modeRow("cold", 0.62, "exploring", "Exploring in cold mode: 9 of 30 trades", 9)]),
    demoAlloc("Breakout (DEMO)", "breakout", 0.45, "unclear", "Unclear: CI includes 0, sized by sampling", 63, -3.4, 4.9, [modeRow("hot", 0.7, "unclear", "Unclear in hot mode: CI includes 0, sized by sampling", 21), modeRow("normal", 0.45, "unclear", "Unclear in normal mode: CI includes 0, sized by sampling", 33), modeRow("cold", 0.45, "exploring", "Exploring in cold mode: 9 of 30 trades", 9)]),
    demoAlloc("Momentum, TJR and Insentos preset (DEMO)", "tjr-preset-momentum", 0.2, "exploring", "Exploring: 14 of 30 trades", 14, null, null, [modeRow("hot", 0.2, "exploring", "Exploring in hot mode: 3 of 30 trades", 3), modeRow("normal", 0.2, "exploring", "Exploring in normal mode: 11 of 30 trades", 11), modeRow("cold", 0.2, "exploring", "Exploring in cold mode: 0 of 30 trades", 0)], ["Momentum, Setuh preset (DEMO)"]),
    demoAlloc("Momentum, Setuh preset (DEMO)", "setuh-preset-momentum", 0.05, "exploring", "Exploring: 9 of 30 trades", 9, null, null, [modeRow("hot", 0.05, "exploring", "Exploring in hot mode: 2 of 30 trades", 2), modeRow("normal", 0.05, "exploring", "Exploring in normal mode: 7 of 30 trades", 7), modeRow("cold", 0.05, "exploring", "Exploring in cold mode: 0 of 30 trades", 0)], ["Momentum, TJR and Insentos preset (DEMO)"]),
    demoAlloc("Quick scalp (DEMO)", "quick-scalp", 0, "paused", "Paused in cold mode: losing (CI below 0 after 31 trades)", 48, -6.0, 1.0, [modeRow("hot", 0.4, "unclear", "Unclear in hot mode: CI includes 0, sized by sampling", 17), modeRow("normal", 0.05, "unclear", "Unclear in normal mode: CI includes 0, sized by sampling", 31), modeRow("cold", 0, "paused", "Paused in cold mode: losing (CI below 0 after 31 trades)", 31)]),
    demoAlloc("Early crowd (DEMO)", "early-crowd", 0, "paused", "Paused: losing", 52, -14.2, -0.9, [modeRow("hot", 0, "paused", "Paused: losing", 20), modeRow("normal", 0, "paused", "Paused: losing", 24), modeRow("cold", 0, "paused", "Paused: losing", 8)]),
  ];
  const allocChamp = { lane: "grad-confirm", name: "Graduation confirm (DEMO)", proven: true, trades: 34, winRatePct: 55.9, netPnlSol: 0.388, meanRetPct: 11.4, ciLowPct: 0.6, ciHighPct: 19.4, profitFactor: 1.62, weight: 0.62, text: "Best lower end of the 95% range of the mean return: +0.6% per trade after 34 trades." };
  ev.push({
    type: "lanes", ts: NOW, minTrades: 30,
    allocator: { enabled: true, floorPct: 5, minTrades: 30, mode: "cold", champion: allocChamp, rows: allocRows, demo: true },
    lanes: labLanes.map((l) => ({ lane: l.lane, name: l.name, on: l.lane !== "deep-sprint", paused: l.lane === "early-crowd" ? "Paused by itself: the 95% range is below 0 after 52 trades (DEMO)" : "", open: l.lane === "breakout" ? 1 : 0, board: bd(Math.floor(l.b.trades / 3), Math.floor(l.b.wins / 3), l.b.netPnlSol / 3, null, null, l.b.profitFactor, l.b.maxDrawdownSol / 2, "not-enough", NE), driftSignals: 5, drift1sPct: 1.5, drift25sPct: 3.9, switchable: true, opts: demoOpts(l.lane) })),
  });
  // SPEC 6g panels: DEMO numbers only
  ev.push({
    type: "insights", ts: NOW, demo: true,
    launchBoost: { enabled: true, maxPoints: 8, coins: 1420, telegramPct: 18, meanSocials: 1.4, overMcapPct: 9, meanBoost: 1.9, serialSkips: 61, creatorBlocks: 3, note: "DEMO numbers. A Telegram link, the number of social links and an initial market cap over 30 SOL add up to 8 points of score (never more), and never carry a coin over the bar alone." },
    deployers: { enabled: true, building: true, historyDays: 1.4, daysNeeded: 3, creators: 920, launches: 1480, bonds: 21, proven: 0, good: 1, blocked: 2, gradRate24hPct: 1.4, note: "Building: our own create events cover 1.4 of the 3 days needed, so no creator gets a boost or a block yet. DEMO numbers.", rows: [
      { creator: "7xKXtg2CW87d97TXJSDpbD5jBkheTqA83TZRuJosgAsU", launches: 9, bonds: 5, lifetimeRatePct: 55.6, recentLaunches: 9, recentRatePct: 55.6, tier: "proven" },
      { creator: "9WzDXwBbmkg8ZTbNMqUxvQRAyrZzDsGYdLVL9zYtAWWM", launches: 7, bonds: 0, lifetimeRatePct: 0, recentLaunches: 7, recentRatePct: 0, tier: "blocked" },
      { creator: "5Q544fKrFoe6tsEbD7S8EmxGTJYAKtTVhAW5Q5pge4j1", launches: 4, bonds: 3, lifetimeRatePct: 75, recentLaunches: 4, recentRatePct: 75, tier: "good" },
    ] },
    block0: { enabled: true, feeStartDate: "2026-12-04", started: false, note: "The block-0 fee starts on 2026-12-04 (announced, the rate is not published yet). Until then this is the baseline: 1420 watched coins logged so far. DEMO numbers.",
      before: { label: "Before the fee", days: 2, coins: 1420, measured: 1380, bundledPct: 22.4, meanBlock0SupplyPct: 6.1, medianFirstBuyOffsetSlots: 1, graduationPct: 1.6 },
      after: { label: "After the fee", days: 0, coins: 0, measured: 0, bundledPct: null, meanBlock0SupplyPct: null, medianFirstBuyOffsetSlots: null, graduationPct: null },
      days: [{ day: "2026-11-29", coins: 790, bundledPct: 23.1, graduationPct: 1.2, afterFee: false }, { day: "2026-11-28", coins: 630, bundledPct: 21.5, graduationPct: 2.1, afterFee: false }] },
    boost: { enabled: false, detecting: true, status: "not observed", watched: 14, coinsWithBoost: 0, needs: 3, open: 0, board: { trades: 0, winRatePct: 0, netPnlSol: 0, meanRetPct: 0, verdictText: "Not enough trades" }, note: "0 of 14 watched coins showed a buy-and-burn after migrating (needs 3 different coins). Until then the lane stays out even when it is switched on. DEMO numbers." },
  });
  // Market mode and metas: DEMO numbers only (a Cold reading with its reasons, and one meta with a runner and three betas)
  ev.push({
    type: "market", ts: NOW, enabled: true, mode: "cold", sinceMs: NOW - 52 * 60_000, updatedMs: NOW - 4 * 60_000, points: -3, demo: true, solUsd: 148.2,
    sizeMult: 0.5, openMult: 0.5, pausedLanes: ["early-crowd", "attention-early", "attention-early-clean", "quick-scalp", "sweep-reclaim", "bos-fvg", "meta-beta"],
    factors: [
      { name: "SOL 24 h", points: -1, text: "SOL 24 h: SOL -6.4% (at or under -5%), cold" },
      { name: "SOL 7 days", points: 0, text: "SOL 7 days: SOL -3.1% (flat)" },
      { name: "Launches per hour", points: 0, text: "Launches per hour: 96.0 against a baseline of 104.0 (0.92x, normal)" },
      { name: "Coins reaching 30/50/85 SOL", points: -1, text: "Coins reaching 30/50/85 SOL: 30 SOL 4.1% (baseline 7.9%), 50 SOL 1.3% (baseline 2.9%), 85 SOL 0.2% (baseline 0.5%), cold" },
      { name: "Median peak market cap", points: -1, text: "Median peak market cap: 33.0 SOL against a baseline of 44.0 SOL (0.75x, at or under 0.8x), cold" },
      { name: "Our win rate", points: 0, text: "Our win rate: 38% over 41 trades (normal)" },
    ],
    metas: [
      { theme: "cyber", label: "cyber", active: true, runnerMint: "DemoRunner", runnerSymbol: "CYBER", runnerMcapSol: 612, runnerDropPct: 8, volumeSol: 340, firstMs: NOW - 48 * 60_000, lastMs: NOW, source: "words", coins: [
        { mint: "DemoRunner", symbol: "CYBER", mcapSol: 612, runnerPct: 100, isRunner: true, gaining: true },
        { mint: "DemoB1", symbol: "CYBERDOG", mcapSol: 52, runnerPct: 8.5, isRunner: false, gaining: true },
        { mint: "DemoB2", symbol: "CYBRCAT", mcapSol: 31, runnerPct: 5.1, isRunner: false, gaining: false },
        { mint: "DemoB3", symbol: "SECUREAPE", mcapSol: 140, runnerPct: 22.9, isRunner: false, gaining: false },
      ] },
      { theme: "x:tweet:1861", label: "Same post (3 coins)", active: false, runnerMint: "DemoX1", runnerSymbol: "MOONCAT", runnerMcapSol: 71, runnerDropPct: 0, volumeSol: 22, firstMs: NOW - 31 * 60_000, lastMs: NOW, source: "x", coins: [
        { mint: "DemoX1", symbol: "MOONCAT", mcapSol: 71, runnerPct: 100, isRunner: true, gaining: true },
        { mint: "DemoX2", symbol: "MOONCAT2", mcapSol: 14, runnerPct: 19.7, isRunner: false, gaining: false },
        { mint: "DemoX3", symbol: "MCAT", mcapSol: 9, runnerPct: 12.7, isRunner: false, gaining: false },
      ] },
    ],
  });
  return ev;
}


/** Made up one minute candles that end near `last`, for the demo stock chart. */
function demoBars(last: number, seed: number): number[][] {
  const out: number[][] = [];
  let px = last * 0.992;
  for (let i = 0; i < 60; i++) {
    const wob = Math.sin(i * 0.7 + seed) * 0.0012 + Math.cos(i * 0.31 + seed * 2) * 0.0009 + 0.00013;
    const o = px, c = o * (1 + wob);
    out.push([NOW - (60 - i) * 60_000, o, Math.max(o, c) * 1.0007, Math.min(o, c) * 0.9993, c]);
    px = c;
  }
  const k = last / px;
  return out.map(([t, o, h, l, c]) => [t, o * k, h * k, l * k, c * k]);
}

/** Open the page with ?demo=1&session=closed to see the stock widgets while the market is closed. */
const demoClosed = () => typeof window !== "undefined" && new URLSearchParams(window.location.search).get("session") === "closed";

/** DEMO stock venue: made up numbers, clearly labelled in the status line. */
function demoStocks(): EngineEvent {
  const closed = demoClosed();
  const lanes = [
    ["orb5", "Opening range breakout, 5 minutes", 14, 6, 41.2, 0.0021], ["orb15", "Opening range breakout, 15 minutes", 9, 3, -12.4, -0.0008],
    ["vwap-pullback", "VWAP trend pullback", 11, 6, 22.9, 0.0012], ["vwap-reversion", "VWAP mean reversion", 8, 3, -5.1, -0.0004],
    ["gap-and-go", "Gap and go", 4, 1, -9.7, -0.0031], ["rvol-momentum", "Relative volume momentum", 12, 6, 18.3, 0.0011],
    ["spy-last-half", "SPY last half hour", 5, 3, 6.0, 0.0006], ["news-momentum", "News momentum", 2, 1, 1.2, 0.0004], ["rsi2-daily", "Daily RSI(2) reversion (swing)", 1, 1, 12.5, 0.011],
  ] as const;
  return {
    type: "stocks", ts: NOW, enabled: true, cryptoEnabled: true, money: "paper", realLocked: "Locked until 100 stock paper trades are reviewed (12 so far).", keysSaved: true, emailSaved: true, finnhubSaved: false,
    connected: true, status: "DEMO: connected to the Alpaca data stream (made up numbers).", session: closed ? "after hours" : "regular", minutesToClose: closed ? null : 187, nextOpenMs: closed ? NOW + 17 * 3_600_000 : null, symbols: 24, cap: 30,
    cash: 9120, unsettled: 0, equity: 10095.4, startCash: 10000, unrealized: 25.4, pnlToday: 41.5, pnlTotal: 95.4, tradesToday: 7, tradesTotal: 66, openCount: 3, paperUnlimited: true, account: "margin", halted: false, killed: false, reviewed: 12, reviewTarget: 100,
    lanes: lanes.map(([id, name, trades, wins, pnl, avg]) => ({ id, name, evidence: "DEMO evidence text. Evidence: weak.", enabled: true, swing: id === "rsi2-daily", trades, wins, open: id === "orb5" ? 1 : 0, pnl, pnlToday: pnl / 4, avgRet: avg, ciLow: avg - 0.004, ciHigh: avg + 0.004, verdict: "Not enough trades yet to judge (needs 20)." })),
    positions: [
      { id: 1, lane: "orb5", symbol: "NVDA", shares: 8, entryPx: 131.2, lastPx: 132.4, stop: 129.9, target: null, pnl: 9.6, entryMs: NOW - 1_200_000, swing: false, bars: demoBars(132.4, 1) },
      { id: 2, lane: "rvol-momentum", symbol: "AMD", shares: 12, entryPx: 164.1, lastPx: 164.9, stop: 162.2, target: null, pnl: 9.6, entryMs: NOW - 800_000, swing: false, bars: demoBars(164.9, 2) },
      { id: 3, lane: "vwap-pullback", symbol: "SPY", shares: 3, entryPx: 602.3, lastPx: 602.9, stop: 600.1, target: 606.7, pnl: 1.8, entryMs: NOW - 400_000, swing: false, bars: demoBars(602.9, 3) },
    ],
    watch: [
      { symbol: "SPY", price: 602.9, spreadBps: 0.3, rvol: 1.3, gapPct: 0.2, vwap: 602.1, vwapDistPct: 0.13, rsi2: 71, ema9: 602.4, ema20: 601.8, atrPct: 0.9, or5High: 601.9, or5Low: 600.7, dayHigh: 603.1, inPlay: false, stale: false, gapper: false },
      { symbol: "NVDA", price: 132.4, spreadBps: 0.8, rvol: 2.1, gapPct: 1.4, vwap: 131.0, vwapDistPct: 1.07, rsi2: 88, ema9: 131.8, ema20: 131.0, atrPct: 2.4, or5High: 131.1, or5Low: 129.9, dayHigh: 132.6, inPlay: true, stale: false, gapper: false },
      { symbol: "ABCD", price: 12.4, spreadBps: 6.1, rvol: 3.4, gapPct: 7.9, vwap: 12.1, vwapDistPct: 2.5, rsi2: 94, ema9: 12.3, ema20: 12.0, atrPct: 5.1, or5High: 12.2, or5Low: 11.7, dayHigh: 12.6, inPlay: true, stale: false, gapper: true },
    ],
    news: [
      { id: "demo:1", ts: NOW - 240_000, source: "Benzinga via Alpaca", headline: "DEMO: Acme beats estimates and raises guidance", url: "", symbols: ["ABCD"], score: 4.5, class: "guidance raise", flags: [], ret5: null, ret15: null, ret60: null },
      { id: "demo:2", ts: NOW - 3_000_000, source: "SEC 8-K", headline: "DEMO: XYZ filed an 8-K: unregistered sale of shares", url: "", symbols: ["XYZ"], score: -2, class: "unregistered sale of shares", flags: ["offering or dilution"], ret5: -0.4, ret15: -0.9, ret60: -1.6 },
    ],
    twins: [{ lane: "orb5", exit: "stop and 2R target", trades: 14, avgRet: 0.0031 }, { lane: "orb5", exit: "hold to the close", trades: 14, avgRet: 0.0009 }],
    recent: [
      { lane: "orb5", symbol: "TSLA", shares: 4, entryMs: NOW - 5_000_000, exitMs: NOW - 3_800_000, entryPx: 240.1, exitPx: 242.0, fees: 0.03, pnl: 7.57, ret: 0.0079, reason: "target" },
      { lane: "rvol-momentum", symbol: "AAPL", shares: 6, entryMs: NOW - 9_000_000, exitMs: NOW - 7_100_000, entryPx: 231.4, exitPx: 230.2, fees: 0.03, pnl: -7.23, ret: -0.0052, reason: "stop" },
      { lane: "vwap-pullback", symbol: "QQQ", shares: 3, entryMs: NOW - 12_000_000, exitMs: NOW - 10_000_000, entryPx: 521.6, exitPx: 523.9, fees: 0.03, pnl: 6.87, ret: 0.0044, reason: "target" },
    ],
  };
}
