// The stock side of the agent graph: nine roles worked out from the stocks state the engine already sends
// (no new engine events), and which of them just did something. Pure functions, so they can be tested.
import type { StocksView } from "./types";

export type StockNodeId = "stock-scanner" | "stock-clock" | "stock-feed" | "stock-news" | "stock-indicators" | "stock-lanes" | "stock-risk" | "stock-executor" | "stock-learning" | "stock-pattern" | "stock-timetravel";
export type Dot = "green" | "amber" | "grey" | "red";

export interface StockNodeDef { id: StockNodeId; name: string; role: string; x: number; y: number }

/** Stage coordinates (the stage is 1000 wide). Two rows of 4 and 5 under the stock hub. */
export const STOCK_HUB = { x: 500, y: 590 };
export const STOCK_NODES: StockNodeDef[] = [
  { id: "stock-clock", name: "Market clock", role: "Knows when the US market is open, closed or on a holiday. Stock widgets dim and crypto takes the main page while it is closed.", x: 200, y: 690 },
  { id: "stock-feed", name: "Stock data feed", role: "The free Alpaca price stream (one exchange, IEX) that brings quotes and one minute bars for the watched symbols.", x: 400, y: 690 },
  { id: "stock-scanner", name: "Stock scanner", role: "Builds the watchlist before the open: liquid ETFs and large companies, plus up to 10 stocks that gapped up.", x: 600, y: 690 },
  { id: "stock-news", name: "News tracker", role: "Reads headlines from Alpaca (Benzinga), SEC filings and the optional Finnhub key and scores them with a fixed keyword list. A headline alone never starts a trade.", x: 800, y: 690 },
  { id: "stock-indicators", name: "Indicators", role: "Works out VWAP, RSI(2), moving averages, relative volume and the opening range for each watched symbol.", x: 100, y: 790 },
  { id: "stock-lanes", name: "Stock strategies", role: "Nine strategy lanes look at the same symbols at the same moment. Each takes its own pretend position so you can see which idea pays after costs.", x: 300, y: 790 },
  { id: "stock-risk", name: "Stock risk guard", role: "Checks buying power, the daily loss limit, the kill switch and the size of one symbol before any pretend trade is allowed.", x: 500, y: 790 },
  { id: "stock-executor", name: "Stock paper executor", role: "Opens and closes the pretend stock positions with a simulated spread, slippage and the small SEC and FINRA fees. It never sends an order to any broker.", x: 700, y: 790 },
  { id: "stock-learning", name: "Stock learning", role: "Counts closed trades per lane, tests each lane with a hold-out check and tracks the 100 trades you review before real money could ever unlock.", x: 900, y: 790 },
  { id: "stock-pattern", name: "Pattern memory", role: "Keeps years of SPY and QQQ history as compact scenarios and finds the past days that look most like now. Its vote changes paper trades only after a weekly check on unseen days says it helps; until then it is shadow only.", x: 300, y: 890 },
  { id: "stock-timetravel", name: "Time Travel", role: "After the market closes it replays past trading days through the same strategies, fees and fill rules in a separate replay ledger, favouring the kinds of day it does worst on. Replay results never count in your paper balance.", x: 700, y: 890 },
];
/** Height of the whole stage with the stock cluster. */
export const STAGE_H = 980;

export interface StockNodeState { dot: Dot; line: string; dim: boolean }

const plural = (n: number, one: string, many = `${one}s`) => `${n} ${n === 1 ? one : many}`;

/** What each node says and how it is lit. `open` is the market clock's answer; `clockLabel` the text for the clock node. */
export function stockNodeStates(v: StocksView | null, open: boolean, clockLabel: string): Record<StockNodeId, StockNodeState> {
  const off = !v || !v.enabled;
  const mk = (dot: Dot, line: string): StockNodeState => ({ dot: off ? "grey" : dot, line: off ? (v ? "Stocks is off" : "Waiting for stocks") : line, dim: off || !open });
  if (!v) {
    const w = mk("grey", "");
    return Object.fromEntries(STOCK_NODES.map((n) => [n.id, w])) as Record<StockNodeId, StockNodeState>;
  }
  const m = v.mem;
  const memNode = (dot: Dot, line: string): StockNodeState => ({ dot: off ? "grey" : dot, line: off ? "Stocks is off" : line, dim: off });
  const gappers = v.watch.filter((w) => w.gapper).length;
  const live = v.watch.filter((w) => !w.stale).length;
  const lanesOn = v.lanes.filter((l) => l.enabled).length;
  const risk: [Dot, string] = v.killed ? ["red", "Kill switch is on"] : v.halted ? ["amber", "Paused: daily loss limit"] : ["green", `Cash ${Math.round(v.cash).toLocaleString("en-US")} dollars, limits ok`];
  return {
    "stock-clock": { ...mk(open ? "green" : "amber", clockLabel), dim: off },
    "stock-feed": { ...mk(v.connected ? "green" : v.keysSaved ? "amber" : "grey", v.connected ? "Connected, free IEX feed" : v.keysSaved ? "Not connected right now" : "Add your Alpaca keys"), dim: off },
    "stock-scanner": mk(v.symbols > 0 ? "green" : "grey", `${v.symbols} of ${v.cap} symbols, ${plural(gappers, "gapper")}`),
    "stock-news": mk(v.news.length > 0 ? "green" : "grey", `${plural(v.news.length, "recent headline")}`),
    "stock-indicators": mk(live > 0 ? "green" : "grey", live > 0 ? `${plural(live, "symbol")} with live numbers` : "Waiting for quotes"),
    "stock-lanes": mk(lanesOn > 0 ? "green" : "grey", `${lanesOn} of ${v.lanes.length} lanes on, ${v.openCount} open`),
    "stock-risk": mk(risk[0], risk[1]),
    "stock-executor": mk(v.openCount > 0 ? "green" : "grey", `${plural(v.openCount, "open position")}, ${plural(v.tradesToday, "trade")} today`),
    "stock-pattern": memNode(m?.memoryReady ? (m.voteActive ? "green" : "amber") : "grey", m?.patternLine || "Waiting for history"),
    "stock-timetravel": memNode(m?.ttRunning ? "green" : "grey", m?.ttLine || "Waiting for the market to close"),
    "stock-learning": mk(v.reviewed >= v.reviewTarget ? "green" : "amber", `${Math.min(v.reviewed, v.reviewTarget)} of ${v.reviewTarget} trades reviewed`),
  };
}

/** The nodes that just did something, from two consecutive stocks states. Nothing on the first state (no past to compare). */
export function stockGlow(prev: StocksView | null, cur: StocksView | null): StockNodeId[] {
  if (!prev || !cur || !cur.enabled) return [];
  const out: StockNodeId[] = [];
  const syms = (v: StocksView) => v.watch.map((w) => w.symbol).join(",");
  const lanesTrades = (v: StocksView) => v.lanes.reduce((a, l) => a + l.trades + l.open, 0);
  if (prev.session !== cur.session) out.push("stock-clock");
  if (prev.connected !== cur.connected) out.push("stock-feed");
  if (syms(prev) !== syms(cur)) out.push("stock-scanner", "stock-indicators");
  if ((prev.news[0]?.id ?? "") !== (cur.news[0]?.id ?? "")) out.push("stock-news");
  if (lanesTrades(prev) !== lanesTrades(cur)) out.push("stock-lanes", "stock-risk");
  if (prev.tradesTotal !== cur.tradesTotal || prev.positions.map((p) => p.id).join() !== cur.positions.map((p) => p.id).join()) out.push("stock-executor");
  if (prev.halted !== cur.halted || prev.killed !== cur.killed) out.push("stock-risk");
  if (prev.reviewed !== cur.reviewed || prev.tradesTotal !== cur.tradesTotal) out.push("stock-learning");
  if (prev.mem?.ttRunning !== cur.mem?.ttRunning) out.push("stock-timetravel");
  if (prev.mem?.voteActive !== cur.mem?.voteActive || prev.mem?.memoryReady !== cur.mem?.memoryReady) out.push("stock-pattern");
  return [...new Set(out)];
}
