// Plain words for the Time Travel and Pattern memory widgets. Pure functions, tested without a screen.
import type { MemLive, MemLoader, MemVerdict, MemView, TtState } from "./memoryTypes.ts";

export const usd = (n: number): string => `${n < 0 ? "-" : n > 0 ? "+" : ""}$${Math.abs(n).toFixed(2)}`;
export const pct = (n: number, d = 0): string => `${(n * 100).toFixed(d)}%`;
export const move = (n: number): string => `${n > 0 ? "+" : ""}${n.toFixed(2)}%`;

export function voteText(v: string): string {
  switch (v) {
    case "boost": return "Boost: the past says go bigger";
    case "reduce": return "Reduce: the past says go smaller";
    case "skip": return "Skip: the past says stay out";
    default: return "Neutral: no clear lean";
  }
}

/** One line for the Time Travel header. */
export function ttLine(t: TtState, on: boolean, stocksOn: boolean): string {
  if (!stocksOn) return "Stocks is off, so Time Travel is idle.";
  if (!on) return "Time Travel is off. Turn it on in Settings, Stocks.";
  if (t.running && t.date) return `Replaying ${t.date} (${t.regime || "day"}) at ${t.clock || "09:30"}, ${t.speed.toFixed(0)} times real speed.`;
  if (t.paused) return `Waiting: ${t.paused}.`;
  return "Waiting for the market to close.";
}

export function loaderLine(l: MemLoader): string {
  if (l.running) return `${l.message} ${l.total > 0 ? `(${l.done} of ${l.total})` : ""}`.trim();
  return l.message || "History has not been loaded yet. It starts by itself after the market closes.";
}

export function verdictLine(v: MemVerdict | null, mode: string): string {
  if (mode === "active") return `Active. ${v?.reason ?? ""}`.trim();
  return `Shadow only: it is computed and shown, but it changes no trade. ${v?.reason ?? "The first check has not run yet."}`.trim();
}

export function coverageText(m: MemView["memory"]): string {
  if (!m || !m.from) return "No history stored yet.";
  return `${m.perSymbol.map((s) => `${s.symbol} ${s.days} days`).join(", ")}, from ${m.from} to ${m.to}.`;
}

/** Widths (0 to 100) for the outcome bars of the similar days: the biggest absolute move fills the bar. */
export function barWidths(list: { after30: number }[]): number[] {
  const m = Math.max(0.05, ...list.map((s) => Math.abs(s.after30)));
  return list.map((s) => Math.round((Math.abs(s.after30) / m) * 100));
}

export function liveLine(l: MemLive): string {
  return `${l.symbol}: expects ${move(l.expected[1] ?? 0)} in 30 minutes, ${pct(l.winProb)} of ${l.used} similar days made money (worth about ${l.ess.toFixed(0)} independent days).`;
}

export function storageNote(m: MemView["memory"]): string {
  if (!m) return "";
  return `${m.scenarios.toLocaleString("en-US")} stored scenarios, file ${m.fileMb.toFixed(0)} MB, memory ${m.indexMb.toFixed(0)} MB.`;
}
