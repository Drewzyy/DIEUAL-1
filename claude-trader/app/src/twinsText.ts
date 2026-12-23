// Plain texts and grouping for the "Same trade, different exits" table (paper only). No React here so node can test it.
import type { TwinLine } from "./types";

export const ALL_LANES = "all";

export const signed = (x: number, digits = 1) => `${x >= 0 ? "+" : ""}${x.toFixed(digits)}`;

/** "-3.1% to +4.2%", or "not enough trades" when there is no range yet. */
export function rangeText(l: Pick<TwinLine, "ciLowPct" | "ciHighPct">): string {
  return l.ciLowPct == null || l.ciHighPct == null ? "not enough trades" : `${signed(l.ciLowPct)}% to ${signed(l.ciHighPct)}%`;
}

/** "+1.2% (finished +0.9%, cut short +2.0%)": how an exit did against the lane's own on the very same trades. */
export function diffText(l: Pick<TwinLine, "variant" | "diffPct" | "fullDiffPct" | "cutDiffPct">): string {
  if (l.variant === "own" || l.diffPct == null) return "";
  const parts = [l.fullDiffPct != null ? `finished ${signed(l.fullDiffPct)}%` : "", l.cutDiffPct != null ? `cut short ${signed(l.cutDiffPct)}%` : ""].filter(Boolean);
  return `${signed(l.diffPct)}%${parts.length ? ` (${parts.join(", ")})` : ""}`;
}

/** Lanes that have twin results, "all lanes" first, then the lane with the most trades. */
export function lanesOf(lines: TwinLine[]): string[] {
  const best = new Map<string, number>();
  for (const l of lines) best.set(l.lane, Math.max(best.get(l.lane) ?? 0, l.trades));
  return [...best.keys()].sort((a, b) => (a === ALL_LANES ? -1 : b === ALL_LANES ? 1 : (best.get(b) ?? 0) - (best.get(a) ?? 0) || a.localeCompare(b)));
}

/** The exits of one lane, the lane's own exit first, then best average return first. */
export function rowsOf(lines: TwinLine[], lane: string): TwinLine[] {
  return lines.filter((l) => l.lane === lane).sort((a, b) => (a.variant === "own" ? -1 : b.variant === "own" ? 1 : b.meanRetPct - a.meanRetPct));
}

/** One sentence under a lane's rows: what the best exit is and how sure that is. */
export function verdictText(rows: TwinLine[]): string {
  const best = rows.find((r) => r.best);
  if (!best) return "Not enough trades yet to name a best exit.";
  if (best.variant === "own") return `The lane's own exit is the best so far (${signed(best.meanRetPct)}% per trade after fees).`;
  const own = rows.find((r) => r.variant === "own");
  const vs = own ? `, against ${signed(own.meanRetPct)}% for its own exit` : "";
  return `${best.label} is the best so far at ${signed(best.meanRetPct)}% per trade after fees${vs}. ${best.clearlyBetter ? "Compared trade by trade, it is clearly ahead of the lane's own exit." : "It is not clearly ahead yet, so it could be luck."}`;
}
