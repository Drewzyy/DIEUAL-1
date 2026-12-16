// Is the US stock market open? The engine sends its own calendar answer (with holidays) in the stocks state; when that is missing or old,
// a plain New York clock is used (regular hours Monday to Friday, no holiday list). Pure functions, no React, no machine time zone needed.
import type { StocksView } from "./types";

const NY = "America/New_York";
export const OPEN_MIN = 9 * 60 + 30;
export const CLOSE_MIN = 16 * 60;
/** A stocks state older than this is not trusted for the open/closed answer. */
export const FRESH_MS = 10 * 60_000;

interface NyParts { y: number; mo: number; d: number; dow: number; min: number }
const DOW: Record<string, number> = { Sun: 0, Mon: 1, Tue: 2, Wed: 3, Thu: 4, Fri: 5, Sat: 6 };

export function nyParts(ms: number): NyParts {
  const f = new Intl.DateTimeFormat("en-US", { timeZone: NY, year: "numeric", month: "numeric", day: "numeric", weekday: "short", hour: "numeric", minute: "numeric", hourCycle: "h23" });
  const o: Record<string, string> = {};
  for (const p of f.formatToParts(new Date(ms))) o[p.type] = p.value;
  return { y: +o.year, mo: +o.month, d: +o.day, dow: DOW[o.weekday] ?? 0, min: (+o.hour % 24) * 60 + +o.minute };
}

/** UTC milliseconds of a New York wall clock time. */
export function nyWallToUtc(y: number, mo: number, d: number, min: number): number {
  const guess = Date.UTC(y, mo - 1, d, 0, min);
  const offset = (t: number) => { const p = nyParts(t); return Date.UTC(p.y, p.mo - 1, p.d, 0, p.min) - Math.floor(t / 60000) * 60000; };
  const first = guess - offset(guess);
  return guess - offset(first);
}

export type Session = "regular" | "premarket" | "after hours" | "closed";

export function clockSession(ms: number): Session {
  const p = nyParts(ms);
  if (p.dow === 0 || p.dow === 6) return "closed";
  if (p.min >= OPEN_MIN && p.min < CLOSE_MIN) return "regular";
  if (p.min >= 4 * 60 && p.min < OPEN_MIN) return "premarket";
  if (p.min >= CLOSE_MIN && p.min < 20 * 60) return "after hours";
  return "closed";
}

/** The next regular open after `ms`, from the plain clock. */
export function clockNextOpen(ms: number): number {
  for (let i = 0; i < 8; i++) {
    const p = nyParts(ms + i * 86_400_000);
    if (p.dow === 0 || p.dow === 6) continue;
    const t = nyWallToUtc(p.y, p.mo, p.d, OPEN_MIN);
    if (t > ms) return t;
  }
  return ms;
}

/** "Mon 9:30 AM ET". Said without a day when it is today. */
export function openText(openMs: number, now: number): string {
  const a = nyParts(openMs), b = nyParts(now);
  const f = new Intl.DateTimeFormat("en-US", { timeZone: NY, weekday: "short", hour: "numeric", minute: "2-digit", hour12: true });
  const parts: Record<string, string> = {};
  for (const p of f.formatToParts(new Date(openMs))) parts[p.type] = p.value;
  const time = `${parts.hour}:${parts.minute} ${parts.dayPeriod} ET`;
  const sameDay = a.y === b.y && a.mo === b.mo && a.d === b.d;
  return sameDay ? `today ${time}` : openMs - now < 86_400_000 && a.dow !== b.dow ? `tomorrow ${time}` : `${parts.weekday} ${time}`;
}

export interface StockClock {
  open: boolean;
  /** Where the answer came from. */
  source: "engine" | "clock";
  /** "Market open" or "Market closed, opens Mon 9:30 AM ET". */
  label: string;
}

export function stockClock(v: StocksView | null, now: number): StockClock {
  const fresh = !!v && v.ts > 0 && Math.abs(now - v.ts) < FRESH_MS;
  const session: Session = fresh ? (v!.session as Session) : clockSession(now);
  const open = session === "regular";
  if (open) return { open, source: fresh ? "engine" : "clock", label: "Market open" };
  const next = fresh && v!.nextOpenMs ? v!.nextOpenMs : clockNextOpen(now);
  const why = session === "premarket" ? " (before the open)" : session === "after hours" ? " (after hours)" : "";
  return { open, source: fresh ? "engine" : "clock", label: `Market closed${why}, opens ${openText(next, now)}` };
}
