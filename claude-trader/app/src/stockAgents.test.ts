import { test } from "node:test";
import assert from "node:assert/strict";
import { STOCK_NODES, stockGlow, stockNodeStates } from "./stockAgents.ts";
import type { StocksView } from "./types.ts";

const v = (o: Partial<StocksView> = {}) => ({
  enabled: true, connected: true, keysSaved: true, session: "regular", symbols: 24, cap: 30, cash: 9120, openCount: 3, tradesToday: 7, tradesTotal: 66, reviewed: 12, reviewTarget: 100, halted: false, killed: false,
  watch: [{ symbol: "SPY", gapper: false, stale: false }, { symbol: "ABCD", gapper: true, stale: false }], news: [{ id: "n1" }], positions: [{ id: 1 }],
  lanes: [{ enabled: true, trades: 4, open: 1 }, { enabled: false, trades: 0, open: 0 }], ...o,
}) as unknown as StocksView;

test("eleven stock roles, inside the stage, none on top of another", () => {
  assert.equal(STOCK_NODES.length, 11);
  assert.equal(new Set(STOCK_NODES.map((n) => n.id)).size, 11);
  for (const a of STOCK_NODES) {
    assert.ok(a.x - 96 >= 0 && a.x + 96 <= 1000, a.id);
    for (const b of STOCK_NODES) if (a !== b && a.y === b.y) assert.ok(Math.abs(a.x - b.x) >= 192, `${a.id} ${b.id}`);
  }
});

test("open market: nodes are lit with real numbers", () => {
  const s = stockNodeStates(v(), true, "Market open");
  assert.equal(s["stock-scanner"].line, "24 of 30 symbols, 1 gapper");
  assert.equal(s["stock-scanner"].dim, false);
  assert.equal(s["stock-lanes"].line, "1 of 2 lanes on, 3 open");
  assert.equal(s["stock-executor"].line, "3 open positions, 7 trades today");
  assert.equal(s["stock-learning"].line, "12 of 100 trades reviewed");
  assert.equal(s["stock-clock"].dot, "green");
});

test("market closed dims the nodes but the clock node stays readable", () => {
  const s = stockNodeStates(v({ session: "closed" }), false, "Market closed, opens Mon 9:30 AM ET");
  assert.equal(s["stock-scanner"].dim, true);
  assert.equal(s["stock-clock"].dim, false);
  assert.equal(s["stock-clock"].line, "Market closed, opens Mon 9:30 AM ET");
  assert.equal(s["stock-clock"].dot, "amber");
});

test("stocks off or silent: every node is grey and dim", () => {
  for (const x of [stockNodeStates(v({ enabled: false }), true, ""), stockNodeStates(null, true, "")]) {
    for (const n of STOCK_NODES) assert.deepEqual([x[n.id].dot, x[n.id].dim], ["grey", true], n.id);
  }
  assert.equal(stockNodeStates(v({ enabled: false }), true, "")["stock-feed"].line, "Stocks is off");
});

test("risk guard shows the kill switch and the daily stop", () => {
  assert.equal(stockNodeStates(v({ killed: true }), true, "")["stock-risk"].dot, "red");
  assert.equal(stockNodeStates(v({ halted: true }), true, "")["stock-risk"].dot, "amber");
});

test("glow comes only from real changes between two states", () => {
  const a = v();
  assert.deepEqual(stockGlow(null, a), []);
  assert.deepEqual(stockGlow(a, a), []);
  assert.deepEqual(stockGlow(a, v({ news: [{ id: "n2" }] as never })), ["stock-news"]);
  assert.ok(stockGlow(a, v({ tradesTotal: 67 })).includes("stock-executor"));
  assert.ok(stockGlow(a, v({ positions: [{ id: 2 }] as never })).includes("stock-executor"));
  assert.deepEqual(stockGlow(a, v({ session: "closed" })), ["stock-clock"]);
  assert.deepEqual(stockGlow(a, v({ enabled: false })), []);
});
