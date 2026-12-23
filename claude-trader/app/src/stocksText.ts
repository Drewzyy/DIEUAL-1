// Plain words and number formats for the Stocks screens. Pure, so they can be tested with node --test. No em dashes.
import type { StocksView, StockLane } from "./types";

export const usd = (n: number, sign = false) => `${sign && n > 0 ? "+" : n < 0 ? "-" : ""}$${Math.abs(n).toLocaleString("en-US", { minimumFractionDigits: 2, maximumFractionDigits: 2 })}`;
export const pct = (n: number | null | undefined, digits = 2, sign = true) => (n == null ? "n/a" : `${sign && n > 0 ? "+" : ""}${n.toFixed(digits)}%`);
export const retPct = (r: number | null | undefined) => (r == null ? "n/a" : pct(r * 100));
export const num = (n: number | null | undefined, digits = 2) => (n == null ? "n/a" : n.toFixed(digits));

/** The one line that says what the stock venue is doing. */
export function stocksStatusLine(v: StocksView | null): string {
  if (!v) return "Stocks has not reported yet.";
  if (!v.enabled) return "Stocks is off.";
  if (v.killed) return "The kill switch is on. No new stock trades.";
  if (!v.keysSaved) return "Add your Alpaca paper keys to start (Settings, Connections).";
  if (v.halted) return "Paused for today: the daily loss limit was reached.";
  return v.status || "Starting.";
}

export function sessionText(v: StocksView): string {
  switch (v.session) {
    case "regular": return v.minutesToClose != null ? `Market open, ${v.minutesToClose} minutes to the close` : "Market open";
    case "premarket": return v.extendedActive ? "Pre-market, extended hours trading" : "Before the open";
    case "after hours": return v.extendedActive ? "After hours, extended hours trading" : "After the close";
    default: return "Market closed";
  }
}

export const MONEY_NOTE = "Both markets use pretend money in this version.";

/** What each Money choice shows. Real for stocks is never available in this version. */
export function moneyChoices(v: StocksView | null): { paper: { on: boolean; label: string }; real: { enabled: boolean; label: string; why: string } } {
  return { paper: { on: true, label: "Paper" }, real: { enabled: false, label: "Real", why: v?.realLocked ?? "Locked until 100 stock paper trades reviewed." } };
}

export function reviewProgress(v: StocksView): string {
  return `${Math.min(v.reviewed, v.reviewTarget)} of ${v.reviewTarget} stock paper trades reviewed`;
}

/** Win rate text for a lane, from real counts only. */
export function laneLine(l: StockLane): string {
  if (l.trades === 0) return l.open > 0 ? `${l.open} open, no closed trades yet` : "No trades yet";
  const win = Math.round((l.wins * 100) / l.trades);
  const avg = l.avgRet == null ? "" : `, average ${retPct(l.avgRet)} per trade`;
  const range = l.ciLow != null && l.ciHigh != null ? ` (range ${retPct(l.ciLow)} to ${retPct(l.ciHigh)})` : "";
  return `${l.trades} trades, ${win}% won${avg}${range}`;
}

const bps = (x: number) => `${x > 0 ? "+" : ""}${x.toFixed(1)}`;

/** Result per trade in basis points (hundredths of a percent), also with less and more slippage than was charged. */
export function slipLine(netBps: number | null | undefined, atSlip: number[] | null | undefined): string {
  if (netBps == null) return "";
  const at = atSlip && atSlip.length === 3 ? ` With 0.5, 2 or 4 slippage per side: ${atSlip.map(bps).join(", ")}.` : "";
  return `${bps(netBps)} basis points per trade after costs.${at}`;
}

/** What buying blindly, and simply holding through the day, earned on the same days. */
export function compareLine(label: string, c: { days: number; controlBps: number | null; holdBps: number | null } | undefined): string {
  if (!c || c.days === 0 || c.controlBps == null || c.holdBps == null) return `${label}: no days with stored prices yet.`;
  return `${label}, ${c.days} days: a random entry ${bps(c.controlBps)} basis points per trade, buy at 9:30 and sell before the close ${bps(c.holdBps)} per day.`;
}

/** The "Set up stocks" steps shown in the app until the first connection works. */
export const SETUP_STEPS: { title: string; body: string }[] = [
  { title: "Make a free Alpaca account", body: "Go to alpaca.markets and choose Sign Up. An email is enough for paper trading. No money and no ID are needed." },
  { title: "Open the Paper account and make keys", body: "After signing in, switch to the Paper account at the top of the page. Find API Keys and press Generate. Copy the Key ID and the Secret right away. The Secret is shown only once." },
  { title: "Paste the keys here", body: "Open Settings, then Connections, then Stocks. Paste the Key ID and the Secret and press Save. They are kept in your computer's secure storage, not in a file." },
  { title: "Press Test connection", body: "The app reads your paper balance and says whether the market is open. Then turn Stocks on in the Markets box." },
];

/** The first step still to do (1 based), or 5 when everything is done. */
export function nextStep(v: StocksView | null): number {
  if (!v || !v.keysSaved) return 1;
  if (!v.enabled) return 4;
  return 5;
}

/** A readable age for a headline. */
export function ageText(ts: number, now: number): string {
  const m = Math.max(0, Math.round((now - ts) / 60000));
  if (m < 1) return "just now";
  if (m < 60) return `${m} min ago`;
  return `${Math.round(m / 60)} h ago`;
}

export const SEC_NOTE = "The SEC asks every program that reads its site to say who it is. Your email is only sent to the SEC for that. It is not a secret and is saved on this computer.";
