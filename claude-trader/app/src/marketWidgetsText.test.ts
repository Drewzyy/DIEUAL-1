import { test } from "node:test";
import assert from "node:assert/strict";
import { candlesOf, pnlSeries, recentCrypto, recentStocks, stockLearningRows } from "./marketWidgetsText.ts";
import type { PositionView, StocksView } from "./types.ts";

test("candles: bad rows dropped, oldest first", () => {
  const cs = candlesOf([[2000, 1, 2, 0.5, 1.5], [1000, 1, 1, 1, 1], [3, 1, 2], [4, NaN, 1, 1, 1]] as number[][]);
  assert.deepEqual(cs.map((c) => c.t), [1000, 2000]);
  assert.deepEqual(candlesOf(undefined), []);
});

const sv = { recent: [
  { lane: "a", symbol: "OLD", shares: 1, entryMs: 1, exitMs: 100, entryPx: 1, exitPx: 1, fees: 0, pnl: 5, ret: 0.05, reason: "target" },
  { lane: "b", symbol: "NEW", shares: 1, entryMs: 1, exitMs: 300, entryPx: 1, exitPx: 1, fees: 0, pnl: -2, ret: -0.02, reason: "stop" },
  { lane: "c", symbol: "MID", shares: 1, entryMs: 1, exitMs: 200, entryPx: 1, exitPx: 1, fees: 0, pnl: 1, ret: 0.01, reason: "time" },
], lanes: [{ id: "x", name: "X lane", enabled: true, trades: 5 }, { id: "y", name: "Y lane", enabled: false, trades: 30 }, { id: "z", name: "Z lane", enabled: true, trades: 40 }] } as unknown as StocksView;

test("stock recent trades newest first and the profit line is a running total", () => {
  assert.deepEqual(recentStocks(sv).map((r) => r.symbol), ["NEW", "MID", "OLD"]);
  assert.equal(recentStocks(sv)[0].pnlText, "-$2.00 (-2.00%)");
  assert.deepEqual(pnlSeries(sv), [5, 6, 4]);
  assert.deepEqual(recentStocks(null), []);
});

test("crypto recent trades: closed only, learning lane left out, newest first", () => {
  const p = (id: number, o: Partial<PositionView>) => ({ id, lane: "momentum", symbol: `S${id}`, state: "CLOSED", entryTs: id * 1000, holdSeconds: 10, pnlSol: 0.1, pnlPct: 2, exitReason: "stop", ...o }) as PositionView;
  const rows = recentCrypto([p(1, {}), p(2, { state: "OPEN" }), p(3, { lane: "explorer" }), p(4, {})]);
  assert.deepEqual(rows.map((r) => r.symbol), ["S4", "S1"]);
  assert.equal(rows[0].pnlText, "+0.1000 SOL (+2.0%)");
});

test("stock learning rows: enabled lanes only, capped at 100 percent", () => {
  assert.deepEqual(stockLearningRows(sv).map((r) => [r.id, r.pct]), [["x", 25], ["z", 100]]);
});
