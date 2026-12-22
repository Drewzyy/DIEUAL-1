// Plain words for learning mode (paper curriculum). Pure functions so they can be tested. No em dashes in any text.
import type { CurriculumView } from "./types.ts";

export const STAGE_NAMES = ["Collecting", "Learning", "Tightening", "Mature"] as const;

/** Where the bot is on its way from "very loose" to "as strict as shipped". */
export function stage(v: Pick<CurriculumView, "active" | "strictness" | "modelN" | "refits" | "startStrictness">): { name: string; step: number; of: number } {
  if (!v.active) return { name: "Off", step: 0, of: 4 };
  if (v.refits === 0) return { name: v.modelN < 150 ? STAGE_NAMES[0] : STAGE_NAMES[1], step: v.modelN < 150 ? 1 : 2, of: 4 };
  if (v.strictness >= 0.95) return { name: STAGE_NAMES[3], step: 4, of: 4 };
  return { name: v.strictness > v.startStrictness + 1e-9 ? STAGE_NAMES[2] : STAGE_NAMES[1], step: v.strictness > v.startStrictness + 1e-9 ? 3 : 2, of: 4 };
}

/** "Strictness 0.30 of 1.00: loose" in words. */
export function strictnessText(s: number): string {
  const word = s < 0.2 ? "very loose" : s < 0.45 ? "loose" : s < 0.7 ? "in between" : s < 0.95 ? "nearly strict" : "as strict as shipped";
  return `${s.toFixed(2)} of 1.00 (${word})`;
}

/** How good the model is, in words a person can use. */
export function qualityText(auc: number | null, n: number): string {
  if (n < 150) return `Too early to tell (${n} trades so far).`;
  if (auc == null) return "Not measured yet.";
  const word = auc < 0.52 ? "no better than a coin flip" : auc < 0.58 ? "slightly better than a coin flip" : auc < 0.68 ? "useful" : "good";
  return `${auc.toFixed(2)} on trades it never saw: ${word}.`;
}

/** Trades per day for the last days as plain bars: the largest value sets the scale. */
export function barHeights(values: number[], max: number): number[] {
  const m = Math.max(1, max, ...values);
  return values.map((v) => Math.round((Math.max(0, v) / m) * 100));
}

export function averagePerDay(days: { learning: number }[]): number {
  const d = days.filter((x) => x.learning > 0);
  return d.length ? Math.round(d.reduce((a, x) => a + x.learning, 0) / d.length) : 0;
}

export function changeText(c: { kind: string; before: number; after: number }): string {
  if (c.kind === "switch") return c.after > 0.5 ? "Learning mode switched on" : "Learning mode switched off";
  const dir = c.after > c.before ? "tightened" : "loosened";
  return `Strictness ${dir} from ${c.before.toFixed(2)} to ${c.after.toFixed(2)}`;
}

export const LEARNING_HELP = "Starts loose to learn fast, then gets pickier as it learns.";

export function resourceLine(r: { ramMb: number; dbMb: number; eventsPerSec: number; heliusCredits?: number; heliusBudget?: number }): string {
  const ram = r.ramMb > 0 ? `${Math.round(r.ramMb)} MB` : "unknown";
  const base = `Engine memory ${ram}, database ${Math.round(r.dbMb)} MB, ${Math.round(r.eventsPerSec)} events a second.`;
  return r.heliusCredits === undefined ? base : `${base} ${heliusLine(r.heliusCredits, r.heliusBudget ?? 0)}`;
}

const group = (n: number) => Math.round(n).toLocaleString("en-US");

/** "Helius use today: 12,400 credits (est.) of 25,000." The count is made on this computer, so it is always marked as an estimate. */
export function heliusLine(credits: number, budget: number): string {
  return budget > 0 ? `Helius use today: ${group(credits)} credits (est.) of ${group(budget)}.` : `Helius use today: ${group(credits)} credits (est.).`;
}

/** How much of the daily budget is used, as a whole percent (never over 999). */
export function heliusPct(credits: number, budget: number): number {
  return budget > 0 ? Math.min(999, Math.round((credits / budget) * 100)) : 0;
}
