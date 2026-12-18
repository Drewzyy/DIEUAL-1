import { test } from "node:test";
import assert from "node:assert/strict";
import { clockNextOpen, clockSession, nyParts, nyWallToUtc, openText, stockClock } from "./marketHours.ts";
import type { StocksView } from "./types.ts";

// 2026-12-16 is a Wednesday. In December New York is UTC-5 (standard time); in July UTC-4 (daylight time).
const utc = (y: number, mo: number, d: number, h: number, mi: number) => Date.UTC(y, mo - 1, d, h, mi);

test("New York wall clock works in winter and summer, whatever the computer's time zone", () => {
  assert.deepEqual(nyParts(utc(2026, 12, 16, 14, 30)), { y: 2026, mo: 12, d: 16, dow: 3, min: 9 * 60 + 30 });
  assert.deepEqual(nyParts(utc(2026, 7, 15, 13, 30)), { y: 2026, mo: 7, d: 15, dow: 3, min: 9 * 60 + 30 });
  assert.equal(nyWallToUtc(2026, 12, 16, 9 * 60 + 30), utc(2026, 12, 16, 14, 30));
  assert.equal(nyWallToUtc(2026, 7, 15, 9 * 60 + 30), utc(2026, 7, 15, 13, 30));
});

test("clock session: regular hours, before, after, night and weekend", () => {
  assert.equal(clockSession(utc(2026, 12, 16, 14, 29)), "premarket");
  assert.equal(clockSession(utc(2026, 12, 16, 14, 30)), "regular");
  assert.equal(clockSession(utc(2026, 12, 16, 20, 59)), "regular");
  assert.equal(clockSession(utc(2026, 12, 16, 21, 0)), "after hours");
  assert.equal(clockSession(utc(2026, 12, 17, 2, 0)), "closed");
  assert.equal(clockSession(utc(2026, 12, 19, 16, 0)), "closed"); // Saturday
});

test("next open skips the weekend", () => {
  assert.equal(clockNextOpen(utc(2026, 12, 18, 22, 0)), utc(2026, 12, 21, 14, 30)); // Friday night -> Monday
  assert.equal(clockNextOpen(utc(2026, 12, 16, 10, 0)), utc(2026, 12, 16, 14, 30)); // morning -> today
  assert.match(openText(utc(2026, 12, 21, 14, 30), utc(2026, 12, 18, 22, 0)), /^Mon 9:30 AM ET$/);
  assert.match(openText(utc(2026, 12, 16, 14, 30), utc(2026, 12, 16, 10, 0)), /^today 9:30 AM ET$/);
  assert.match(openText(utc(2026, 12, 17, 14, 30), utc(2026, 12, 16, 23, 0)), /^tomorrow 9:30 AM ET$/);
});

const view = (o: Partial<StocksView>) => ({ ts: utc(2026, 12, 16, 15, 0), session: "regular", nextOpenMs: null, ...o }) as StocksView;

test("the engine's answer is used while it is fresh", () => {
  const now = utc(2026, 12, 16, 15, 1);
  const open = stockClock(view({}), now);
  assert.deepEqual([open.open, open.source, open.label], [true, "engine", "Market open"]);
  // a holiday: the plain clock says open, the engine says closed
  const hol = stockClock(view({ session: "closed", nextOpenMs: utc(2026, 12, 17, 14, 30) }), now);
  assert.equal(hol.open, false);
  assert.equal(hol.source, "engine");
  assert.match(hol.label, /^Market closed, opens tomorrow 9:30 AM ET$/);
});

test("an old or missing state falls back to the New York clock", () => {
  const night = utc(2026, 12, 18, 23, 0);
  const a = stockClock(null, night);
  assert.deepEqual([a.open, a.source], [false, "clock"]);
  assert.match(a.label, /^Market closed \(after hours\), opens Mon 9:30 AM ET$/);
  const stale = stockClock(view({ ts: night - 3_600_000, session: "regular" }), night);
  assert.equal(stale.source, "clock");
  assert.equal(stale.open, false);
  assert.equal(stockClock(null, utc(2026, 12, 16, 16, 0)).open, true);
  assert.doesNotMatch(a.label, /\u2014/);
});

test("after hours and before the open say so", () => {
  const now = utc(2026, 12, 16, 22, 0);
  assert.match(stockClock(view({ ts: now, session: "after hours", nextOpenMs: utc(2026, 12, 17, 14, 30) }), now).label, /\(after hours\)/);
  assert.match(stockClock(view({ ts: now, session: "premarket", nextOpenMs: utc(2026, 12, 17, 14, 30) }), now).label, /\(before the open\)/);
});

test("extended hours keep the stock side lit, and a fully closed market does not", () => {
  const ah = utc(2026, 12, 16, 22, 0); // 5:00 pm New York
  const on = stockClock(view({ ts: ah, session: "after hours", extendedActive: true, extendedOn: true, nextOpenMs: utc(2026, 12, 17, 14, 30) }), ah);
  assert.deepEqual([on.open, on.active, on.extended, on.sessionLabel], [false, true, true, "After hours"]);
  assert.equal(on.label, "Extended hours, after hours");
  const pre = utc(2026, 12, 16, 13, 0); // 8:00 am New York
  const p = stockClock(view({ ts: pre, session: "premarket", extendedActive: true, extendedOn: true }), pre);
  assert.deepEqual([p.active, p.extended, p.sessionLabel, p.label], [true, true, "Pre-market", "Extended hours, pre-market"]);
  // switched off: the old behavior, dimmed and crypto takes over
  const off = stockClock(view({ ts: ah, session: "after hours", extendedActive: false, extendedOn: false, nextOpenMs: utc(2026, 12, 17, 14, 30) }), ah);
  assert.deepEqual([off.active, off.extended], [false, false]);
  assert.match(off.label, /^Market closed \(after hours\)/);
  // after hours on but only pre-market is switched on: the engine says it is not active
  const preOnly = stockClock(view({ ts: ah, session: "after hours", extendedActive: false, extendedOn: true }), ah);
  assert.equal(preOnly.active, false);
  // night and weekend are fully closed whatever the setting says
  const night = utc(2026, 12, 17, 2, 0);
  assert.deepEqual([stockClock(view({ ts: night, session: "closed", extendedOn: true }), night).active, stockClock(null, utc(2026, 12, 19, 16, 0)).sessionLabel], [false, "Closed"]);
  // an old state falls back to the clock and the last known switch
  const stale = stockClock(view({ ts: ah - 3_600_000, session: "regular", extendedOn: true }), ah);
  assert.deepEqual([stale.source, stale.extended, stale.sessionLabel], ["clock", true, "After hours"]);
  assert.doesNotMatch(on.label + off.label + p.label, /\u2014/);
});
