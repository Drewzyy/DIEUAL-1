import { test } from "node:test";
import assert from "node:assert/strict";
import { SLICES, sameSlices } from "./widgetSlices.ts";
import { WIDGETS } from "./layout.ts";
import type { EngineState } from "./useEngine.ts";

const st = (o: Record<string, unknown>) => ({ activity: [], stats: null, positions: [], ...o }) as unknown as EngineState;

test("every dashboard widget has a slice list", () => {
  for (const w of WIDGETS) assert.ok(w.id in SLICES, w.id);
});

test("a widget redraws only when its own parts changed", () => {
  const a = st({});
  assert.equal(sameSlices("feed", a, { ...a, stats: {} } as EngineState), true);
  assert.equal(sameSlices("feed", a, { ...a, activity: [] } as EngineState), false);
  assert.equal(sameSlices("performance", a, { ...a, stats: {} } as EngineState), false);
});

test("an unknown widget compares everything", () => {
  const a = st({});
  assert.equal(sameSlices("nope", a, { ...a, stats: {} } as EngineState), false);
});

test("the stock widgets redraw on a stocks change only; recent crypto trades on positions only", () => {
  const a = st({});
  for (const id of ["stockschart", "stockspnl", "stockslearning", "stockstrades", "stockspos"]) {
    assert.deepEqual(SLICES[id], ["stocks"], id);
    assert.equal(sameSlices(id, a, { ...a, stats: {} } as EngineState), true, id);
    assert.equal(sameSlices(id, a, { ...a, stocks: {} } as unknown as EngineState), false, id);
  }
  assert.deepEqual(SLICES.recenttrades, ["positions"]);
  assert.equal(sameSlices("recenttrades", a, { ...a, positions: [] } as EngineState), false);
  assert.equal(sameSlices("recenttrades", a, { ...a, stats: {} } as EngineState), true);
});
