import { test } from "node:test";
import assert from "node:assert/strict";
import { collapseBuffer } from "./visibility.ts";
import type { EngineEvent } from "./types.ts";

const ev = (x: unknown) => x as EngineEvent;
const act = (n: number) => ev({ type: "activity", ts: n, agent: "executor", text: `a${n}`, mint: null });
const stats = (n: number, lanes: unknown[]) => ev({ type: "stats", ts: n, lanes });

test("pulses are dropped and the latest copy per kind is kept", () => {
  const out = collapseBuffer([ev({ type: "pulse", from: "a", to: "b", text: "x" }), stats(1, []), stats(2, []), ev({ type: "kill", killed: false })]);
  assert.deepEqual(out.map((e) => e.type), ["stats", "kill"]);
  assert.equal((out[0] as { ts: number }).ts, 2);
});

test("status is kept once per agent", () => {
  const s = (agent: string, line: string) => ev({ type: "status", agent, color: "green", line });
  const out = collapseBuffer([s("executor", "1"), s("scam-shield", "2"), s("executor", "3")]);
  assert.equal(out.length, 2);
  assert.equal((out.find((e) => e.type === "status" && e.agent === "executor") as { line: string }).line, "3");
});

test("the rest is capped to the newest events, order kept", () => {
  const out = collapseBuffer(Array.from({ length: 1000 }, (_, i) => act(i)), 500);
  assert.equal(out.length, 500);
  assert.equal((out[0] as { ts: number }).ts, 500);
  assert.equal((out[499] as { ts: number }).ts, 999);
});

test("an equity line sent only in a dropped stats event is not lost", () => {
  const out = collapseBuffer([stats(1, [{ lane: "a", equity: [1, 2, 3] }]), stats(2, [{ lane: "a", equity: [], equitySame: true }])]);
  assert.equal(out.length, 1);
  const lane = (out[0] as unknown as { lanes: { equity: number[]; equitySame: boolean }[] }).lanes[0];
  assert.deepEqual(lane.equity, [1, 2, 3]);
  assert.equal(lane.equitySame, false);
});
