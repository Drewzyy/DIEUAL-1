import { test } from "node:test";
import assert from "node:assert/strict";
import { diffText, lanesOf, rangeText, rowsOf, verdictText } from "./twinsText.ts";
import type { TwinLine } from "./types.ts";

const line = (lane: string, variant: string, over: Partial<TwinLine> = {}): TwinLine => ({
  lane, variant, label: variant, trades: 30, winRatePct: 40, avgPnlSol: 0, meanRetPct: 0, ciLowPct: -1, ciHighPct: 1, cutShort: 0, best: false, clearlyBetter: false, ...over,
});

test("lanes list puts all lanes first and then the busiest lane", () => {
  const lines = [line("a", "own", { trades: 5 }), line("b", "own", { trades: 50 }), line("all", "own", { trades: 55 })];
  assert.deepEqual(lanesOf(lines), ["all", "b", "a"]);
});

test("rows of a lane start with its own exit, then the best average return", () => {
  const lines = [line("a", "ladder", { meanRetPct: 2 }), line("a", "own", { meanRetPct: -3 }), line("a", "trail25", { meanRetPct: 5 }), line("b", "own")];
  assert.deepEqual(rowsOf(lines, "a").map((r) => r.variant), ["own", "trail25", "ladder"]);
});

test("the verdict names the best exit and says when the ranges overlap", () => {
  const rows = [line("a", "own", { meanRetPct: -1 }), line("a", "trail25", { meanRetPct: 4, best: true, label: "25% trail" })];
  assert.match(verdictText(rows), /25% trail is the best so far at \+4\.0%.*against -1\.0%.*could be luck/);
  rows[1].clearlyBetter = true;
  assert.match(verdictText(rows), /clearly ahead of/);
  assert.match(verdictText([line("a", "own")]), /Not enough trades/);
});

test("a missing range reads as not enough trades", () => {
  assert.equal(rangeText({ ciLowPct: null, ciHighPct: null }), "not enough trades");
  assert.equal(rangeText({ ciLowPct: -3.14, ciHighPct: 4.2 }), "-3.1% to +4.2%");
});

test("the same-trade difference shows finished and cut short apart, and nothing for the own exit", () => {
  assert.equal(diffText({ variant: "own", diffPct: 1 }), "");
  assert.equal(diffText({ variant: "ladder", diffPct: 2.04, fullDiffPct: -1, cutDiffPct: 5 }), "+2.0% (finished -1.0%, cut short +5.0%)");
  assert.equal(diffText({ variant: "ladder", diffPct: null }), "");
});
