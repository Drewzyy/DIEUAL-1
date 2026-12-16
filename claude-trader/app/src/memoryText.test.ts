import test from "node:test";
import assert from "node:assert/strict";
import { barWidths, coverageText, liveLine, loaderLine, ttLine, verdictLine, voteText } from "./memoryText.ts";

const t = { running: false, paused: null, date: null, regime: "", clock: "", pct: 0, speed: 60, tradesDay: 0, pnlDay: 0 };

test("the Time Travel line says why it waits and what it replays", () => {
  assert.match(ttLine(t, true, false), /Stocks is off/);
  assert.match(ttLine(t, false, true), /off/);
  assert.match(ttLine({ ...t, paused: "running on battery" }, true, true), /battery/);
  assert.match(ttLine({ ...t, running: true, date: "2020-03-16", regime: "crash", clock: "10:05" }, true, true), /2020-03-16 \(crash\) at 10:05, 60 times/);
});

test("shadow and active are never confused", () => {
  assert.match(verdictLine(null, "shadow"), /Shadow only/);
  assert.match(verdictLine({ status: "active", reason: "Beat it.", testDays: 90, meanGain: 0.1, ts: 1 }, "active"), /^Active\. Beat it/);
  assert.match(voteText("skip"), /stay out/);
  assert.match(voteText("whatever"), /Neutral/);
});

test("bars are proportional and loader and coverage text read plainly", () => {
  assert.deepEqual(barWidths([{ after30: 0.2 }, { after30: -0.4 }, { after30: 0 }]), [50, 100, 0]);
  assert.deepEqual(barWidths([]), []);
  assert.match(loaderLine({ phase: "", running: false, done: 0, total: 0, feed: "", message: "", lastTs: 0 }), /starts by itself/);
  assert.equal(loaderLine({ phase: "minutes", running: true, done: 3, total: 9, feed: "", message: "Reading.", lastTs: 0 }), "Reading. (3 of 9)");
  assert.match(coverageText({ scenarios: 10, perSymbol: [{ symbol: "SPY", days: 5, rows: 10 }], from: "2020-01-02", to: "2020-01-09", fileMb: 1, indexMb: 1, liveTrades: 0 }), /SPY 5 days, from 2020-01-02/);
  assert.match(liveLine({ symbol: "QQQ", ts: 1, used: 50, ess: 22.4, expected: [0.1, 0.12, 0.2, 0.3], winProb: 0.62, vote: "boost", similar: [] }), /QQQ: expects \+0.12% in 30 minutes, 62% of 50/);
  for (const s of [ttLine(t, true, true), voteText("boost"), verdictLine(null, "shadow")]) assert.ok(!s.includes("\u2014"));
});
