/** Mirrors engine/src/stocks/memory.rs `view_json`: pattern memory and Time Travel (stocks, paper only). */
export interface MemSimilar { date: string; time: string; distance: number; after30: number; toClose: number }
export interface MemLive { symbol: string; ts: number; used: number; ess: number; expected: number[]; winProb: number; vote: string; similar: MemSimilar[] }
export interface MemLoader { phase: string; running: boolean; done: number; total: number; feed: string; message: string; lastTs: number }
export interface MemVerdict { status: string; reason: string; testDays: number; meanGain: number; ts: number }
export interface TtState { running: boolean; paused: string | null; date: string | null; regime: string; clock: string; pct: number; speed: number; tradesDay: number; pnlDay: number }
export interface MemView {
  ts: number; memoryOn: boolean; timeTravelOn: boolean; storeOk: boolean; voteMode: "active" | "shadow";
  settings: { memory: { enabled: boolean; retentionYears: number; k: number; vote: boolean }; timeTravel: { enabled: boolean; speed: number; pauseOnBattery: boolean } };
  verdict: MemVerdict | null; loader: MemLoader; eventNote: string; tt: TtState; live: MemLive[];
  memory?: { scenarios: number; perSymbol: { symbol: string; days: number; rows: number }[]; from: string; to: string; fileMb: number; indexMb: number; liveTrades: number };
  ttTotals?: { days: number; trades: number; winRate: number; pnl: number; lanes: { lane: string; trades: number; winRate: number; pnl: number }[]; regimes: { regime: string; days: number; trades: number; winRate: number }[] };
}
