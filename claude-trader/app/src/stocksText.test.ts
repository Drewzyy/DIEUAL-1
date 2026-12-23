import { test } from "node:test";
import assert from "node:assert/strict";
import { usd, pct, retPct, stocksStatusLine, sessionText, moneyChoices, reviewProgress, laneLine, SETUP_STEPS, nextStep, ageText, SEC_NOTE, MONEY_NOTE, slipLine, compareLine } from "./stocksText.ts";
import type { StocksView, StockLane } from "./types.ts";

const v = (o: Partial<StocksView> = {}): StocksView => ({ ts: 0, enabled: true, cryptoEnabled: true, money: "paper", realLocked: "Locked until 100 stock paper trades are reviewed (4 so far).", keysSaved: true, emailSaved: false, finnhubSaved: false, connected: true, status: "Connected.", session: "regular", minutesToClose: 42, nextOpenMs: null, symbols: 20, cap: 30, cash: 0, unsettled: 0, equity: 0, startCash: 10000, unrealized: 0, pnlToday: 0, pnlTotal: 0, tradesToday: 0, tradesTotal: 0, openCount: 0, paperUnlimited: true, account: "margin", halted: false, killed: false, reviewed: 4, reviewTarget: 100, lanes: [], positions: [], watch: [], news: [], twins: [], recent: [], ...o });
const lane = (o: Partial<StockLane> = {}): StockLane => ({ id: "orb5", name: "x", evidence: "", enabled: true, swing: false, trades: 0, wins: 0, open: 0, pnl: 0, pnlToday: 0, avgRet: null, ciLow: null, ciHigh: null, verdict: "", ...o });

test("money and percent formats", () => {
  assert.equal(usd(1234.5), "$1,234.50");
  assert.equal(usd(-3), "-$3.00");
  assert.equal(usd(3, true), "+$3.00");
  assert.equal(pct(1.234), "+1.23%");
  assert.equal(pct(null), "n/a");
  assert.equal(retPct(0.0123), "+1.23%");
  assert.equal(retPct(-0.02), "-2.00%");
});

test("status line follows the state in plain words", () => {
  assert.equal(stocksStatusLine(null), "Stocks has not reported yet.");
  assert.equal(stocksStatusLine(v({ enabled: false })), "Stocks is off.");
  assert.match(stocksStatusLine(v({ keysSaved: false })), /Alpaca paper keys/);
  assert.match(stocksStatusLine(v({ killed: true })), /kill switch/);
  assert.match(stocksStatusLine(v({ halted: true })), /daily loss/);
  assert.equal(stocksStatusLine(v()), "Connected.");
});

test("session text", () => {
  assert.equal(sessionText(v()), "Market open, 42 minutes to the close");
  assert.equal(sessionText(v({ session: "premarket" })), "Before the open");
  assert.equal(sessionText(v({ session: "closed" })), "Market closed");
});

test("real money for stocks is never available and says why", () => {
  const m = moneyChoices(v());
  assert.equal(m.real.enabled, false);
  assert.equal(m.paper.on, true);
  assert.match(m.real.why, /Locked until 100 stock paper trades/);
  assert.equal(moneyChoices(null).real.why, "Locked until 100 stock paper trades reviewed.");
  assert.equal(reviewProgress(v()), "4 of 100 stock paper trades reviewed");
  assert.equal(reviewProgress(v({ reviewed: 400 })), "100 of 100 stock paper trades reviewed");
});

test("lane lines use only real counts", () => {
  assert.equal(laneLine(lane()), "No trades yet");
  assert.equal(laneLine(lane({ open: 2 })), "2 open, no closed trades yet");
  assert.equal(laneLine(lane({ trades: 10, wins: 4, avgRet: 0.002, ciLow: -0.004, ciHigh: 0.008 })), "10 trades, 40% won, average +0.20% per trade (range -0.40% to +0.80%)");
  assert.equal(laneLine(lane({ trades: 3, wins: 3 })), "3 trades, 100% won");
});

test("setup steps are in order and the next step follows the state", () => {
  assert.equal(SETUP_STEPS.length, 4);
  assert.match(SETUP_STEPS[0].body, /alpaca\.markets/);
  assert.equal(nextStep(null), 1);
  assert.equal(nextStep(v({ keysSaved: false })), 1);
  assert.equal(nextStep(v({ enabled: false })), 4);
  assert.equal(nextStep(v()), 5);
});

test("headline age", () => {
  assert.equal(ageText(1000, 1000), "just now");
  assert.equal(ageText(0, 5 * 60000), "5 min ago");
  assert.equal(ageText(0, 3 * 3600000), "3 h ago");
});

test("no text on the stocks screens uses an em dash", () => {
  const all = [SEC_NOTE, MONEY_NOTE, ...SETUP_STEPS.flatMap((s) => [s.title, s.body]), moneyChoices(null).real.why, stocksStatusLine(v({ halted: true })), sessionText(v())];
  for (const t of all) assert.ok(!/—|–/.test(t), t);
});

test("session text names the extended hours sessions", () => {
  const v = (o: object) => ({ session: "after hours", minutesToClose: null, ...o }) as never;
  assert.equal(sessionText(v({ extendedActive: true })), "After hours, extended hours trading");
  assert.equal(sessionText(v({ session: "premarket", extendedActive: true })), "Pre-market, extended hours trading");
  assert.equal(sessionText(v({ extendedActive: false })), "After the close");
  assert.equal(sessionText(v({ session: "premarket" })), "Before the open");
});

test("the per trade line shows the cost sensitivity only when it is known", () => {
  assert.equal(slipLine(null, null), "");
  assert.equal(slipLine(1.25, null), "+1.3 basis points per trade after costs.");
  assert.equal(slipLine(-1, [2, -1, -5]), "-1.0 basis points per trade after costs. With 0.5, 2 or 4 slippage per side: +2.0, -1.0, -5.0.");
});

test("the yardstick line", () => {
  assert.equal(compareLine("Replayed days", undefined), "Replayed days: no days with stored prices yet.");
  assert.equal(compareLine("Live paper days", { days: 3, controlBps: -5.25, holdBps: 2 }), "Live paper days, 3 days: a random entry -5.3 basis points per trade, buy at 9:30 and sell before the close +2.0 per day.");
});
