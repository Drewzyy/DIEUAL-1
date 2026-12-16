// Low power while the window is hidden: pure helpers (no React), so they can be tested with node --test.
import type { EngineEvent } from "./types";

/** How many events are kept while the window is hidden. */
export const HIDDEN_CAP = 500;

/** Event kinds where only the newest copy matters. Status is one per agent, handled below. */
const LATEST_ONLY = new Set([
  "positions", "stats", "kill", "learning", "curriculum", "skipped", "extension", "feed-health", "funnel", "lab", "lanes",
  "x-monitor", "flow", "insights", "market", "shield-summary", "stocks",
]);

/**
 * Shrink the buffer while the window is hidden: latest copy per kind (per agent for status), pulses dropped (they are only an
 * animation), at most `cap` of the rest. Order is kept. Nothing here changes what the engine does.
 */
export function collapseBuffer(buf: EngineEvent[], cap = HIDDEN_CAP): EngineEvent[] {
  if (buf.length <= 1) return buf.filter((e) => e.type !== "pulse");
  const seen = new Set<string>();
  const out: EngineEvent[] = [];
  let rest = 0;
  for (let i = buf.length - 1; i >= 0; i--) {
    const e = buf[i];
    if (e.type === "pulse") continue;
    const key = e.type === "status" ? `status:${e.agent}` : LATEST_ONLY.has(e.type) ? e.type : null;
    if (key) {
      if (seen.has(key)) continue;
      seen.add(key);
      out.push(e);
    } else if (rest < cap) {
      rest++;
      out.push(e);
    }
  }
  out.reverse();
  return fixStatsDelta(out, buf);
}

/**
 * A stats event leaves out the equity line of a lane that did not change since the previous one (equitySame). If the earlier
 * events that carried the line were dropped, take the line from them, so no chart update is lost.
 */
function fixStatsDelta(kept: EngineEvent[], all: EngineEvent[]): EngineEvent[] {
  const idx = kept.findIndex((e) => e.type === "stats");
  if (idx < 0) return kept;
  const last = kept[idx];
  if (last.type !== "stats" || !last.lanes.some((l) => l.equitySame)) return kept;
  const lanes = last.lanes.map((l) => {
    if (!l.equitySame) return l;
    for (let i = all.length - 1; i >= 0; i--) {
      const e = all[i];
      if (e === last || e.type !== "stats") continue;
      const prev = e.lanes.find((p) => p.lane === l.lane && !p.equitySame);
      if (prev) return { ...l, equity: prev.equity, equitySame: false };
    }
    return l;
  });
  const next = kept.slice();
  next[idx] = { ...last, lanes };
  return next;
}
