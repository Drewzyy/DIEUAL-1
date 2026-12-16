// Plain data helpers for the market widgets (recent trades, stock chart candles, stock learning). Pure, so they can be tested.
import type { PositionView, StocksView } from "./types";
import type { Candle } from "./chartScale";

export interface Row { key: string; symbol: string; lane: string; reason: string; pnl: number; pnlText: string }

const LANE: Record<string, string> = { momentum: "Momentum", "dip-40pct": "Dip variant", "deep-sprint": "Deep sprint", shadow: "Test lane" };
const usd = (n: number, sign = false) => `${sign && n > 0 ? "+" : n < 0 ? "-" : ""}$${Math.abs(n).toLocaleString("en-US", { minimumFractionDigits: 2, maximumFractionDigits: 2 })}`;
const retPct = (r: number) => `${r > 0 ? "+" : ""}${(r * 100).toFixed(2)}%`;
const sgn = (n: number, d = 4) => `${n > 0 ? "+" : ""}${n.toFixed(d)}`;

/** Newest first, closed only, the learning lane left out (it is counted on the Learning stage card). */
export function recentCrypto(positions: PositionView[], max = 8): Row[] {
  return positions
    .filter((p) => p.state === "CLOSED" && p.lane !== "explorer")
    .slice()
    .sort((a, b) => b.entryTs + b.holdSeconds * 1000 - (a.entryTs + a.holdSeconds * 1000))
    .slice(0, max)
    .map((p) => ({ key: `c${p.id}`, symbol: p.symbol, lane: LANE[p.lane] ?? p.lane, reason: p.exitReason || "closed", pnl: p.pnlSol, pnlText: `${sgn(p.pnlSol)} SOL (${sgn(p.pnlPct, 1)}%)` }));
}

export function recentStocks(v: StocksView | null, max = 8): Row[] {
  if (!v) return [];
  return v.recent
    .slice()
    .sort((a, b) => b.exitMs - a.exitMs)
    .slice(0, max)
    .map((t, i) => ({ key: `s${t.exitMs}-${i}`, symbol: t.symbol, lane: t.lane, reason: t.reason, pnl: t.pnl, pnlText: `${usd(t.pnl, true)} (${retPct(t.ret)})` }));
}

/** `[start, open, high, low, close]` rows from the engine, oldest first. Bad rows are dropped. */
export function candlesOf(bars: number[][] | undefined | null): Candle[] {
  const out: Candle[] = [];
  for (const b of bars ?? []) {
    if (!Array.isArray(b) || b.length < 5 || !b.every((x) => Number.isFinite(x))) continue;
    out.push({ t: b[0], o: b[1], h: b[2], l: b[3], c: b[4] });
  }
  return out.sort((a, b) => a.t - b.t);
}

/** Running total of the profit from closed stock trades, oldest first. */
export function pnlSeries(v: StocksView): number[] {
  let sum = 0;
  return v.recent.slice().sort((a, b) => a.exitMs - b.exitMs).map((t) => (sum += t.pnl));
}

export const VERDICT_TRADES = 20;
export function stockLearningRows(v: StocksView): { id: string; name: string; trades: number; pct: number }[] {
  return v.lanes.filter((l) => l.enabled).map((l) => ({ id: l.id, name: l.name, trades: l.trades, pct: Math.min(100, Math.round((l.trades * 100) / VERDICT_TRADES)) }));
}
