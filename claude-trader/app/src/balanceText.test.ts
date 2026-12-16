import { test } from "node:test";
import assert from "node:assert/strict";
import { balance } from "./balanceText.ts";

test("combined total is crypto at the SOL price plus stock equity", () => {
  const b = balance({ balanceSol: 10, solUsd: 150, stocksEquity: 10095.4 });
  assert.equal(b.mode, "combined");
  assert.equal(b.cryptoUsd, 1500);
  assert.ok(Math.abs((b.totalUsd as number) - 11595.4) < 1e-9);
});

test("stocks off: crypto only", () => {
  const b = balance({ balanceSol: 2, solUsd: 100, stocksEquity: null });
  assert.deepEqual([b.mode, b.totalUsd], ["crypto", 200]);
});

test("an unknown SOL price never gives a wrong total", () => {
  for (const p of [0, -1, NaN, null, undefined]) {
    const b = balance({ balanceSol: 10, solUsd: p as number, stocksEquity: 5000 });
    assert.deepEqual([b.mode, b.totalUsd, b.cryptoUsd, b.priceKnown], ["separate", null, null, false]);
  }
});

test("a stock account of zero still counts as stocks being on", () => {
  assert.equal(balance({ balanceSol: 1, solUsd: 100, stocksEquity: 0 }).totalUsd, 100);
});
