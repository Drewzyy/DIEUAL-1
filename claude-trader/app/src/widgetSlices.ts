// Which parts of the engine state each dashboard widget reads. A widget is redrawn only when one of ITS parts changed,
// so a flush that only carried a new status or activity line no longer redraws the whole screen.
import type { EngineState } from "./useEngine.ts";

export const SLICES: Record<string, (keyof EngineState)[]> = {
  stocksbar: ["stocks"],
  stockspos: ["stocks"],
  stockschart: ["stocks"],
  stockspnl: ["stocks"],
  stockslearning: ["stocks"],
  stockstrades: ["stocks"],
  recenttrades: ["positions"],
  stockslanes: ["stocks"],
  stockstimetravel: ["stocks"],
  stockspatterns: ["stocks"],
  stockswatch: ["stocks"],
  stocksnews: ["stocks"],
  graph: ["agents", "decisions", "pulses", "xmon", "feed", "stocks"],
  feed: ["activity"],
  funnel: ["funnel", "flow"],
  xcommunity: ["xmon"],
  thesis: ["xmon", "market"],
  followed: ["xmon"],
  watchlist: ["watchlist", "links"],
  positions: ["positions"],
  shield: ["shield", "verdicts", "skipped"],
  chart: ["positions"],
  learningstage: ["curriculum"],
  learning: ["learning"],
  champion: ["lanes"],
  lab: ["lab", "lanes"],
  fees: ["stats"],
  performance: ["stats"],
  settings: [],
};

/** True when the widget `id` would draw the same from `a` and `b`. An unknown widget compares everything. */
export function sameSlices(id: string, a: EngineState, b: EngineState): boolean {
  if (a === b) return true;
  const keys = SLICES[id] ?? (Object.keys(a) as (keyof EngineState)[]);
  return keys.every((k) => a[k] === b[k]);
}
