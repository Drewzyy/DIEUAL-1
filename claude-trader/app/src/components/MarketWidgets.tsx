// Dashboard widgets that exist in a Crypto and a Stocks version: recent trades (one component, a market prop),
// the stock position chart, the stock P/L and equity card and the stock learning card.
import { useContext, useMemo, useRef, useState } from "react";
import { bodyRect, fmtPrice, yRange, yScale } from "../chartScale";
import type { StockPosition, StocksView } from "../types";
import type { Market } from "../layout";
import type { EngineState } from "../useEngine";
import { num, pct, usd } from "../stocksText";
import { pnlSeries, recentCrypto, recentStocks, stockLearningRows, candlesOf, type Row } from "../marketWidgetsText";
import { SizeCtx, chartHeight, useBoxWidth } from "./chartBox";

const cls = (n: number) => (n < 0 ? "neg" : n > 0 ? "pos" : "");
const Empty = ({ children }: { children: string }) => <div className="empty">{children}</div>;

function TradeRows({ rows }: { rows: Row[] }) {
  return (
    <div className="tradelist">
      {rows.map((r) => (
        <div className="trow" key={r.key}>
          <b className="tsym" title={r.symbol}>{r.symbol}</b>
          <span className="tlane">{r.lane}</span>
          <span className="treason">{r.reason}</span>
          <span className={`tpl ${cls(r.pnl)}`}>{r.pnlText}</span>
        </div>
      ))}
    </div>
  );
}

/** Recent closed trades for one market. */
export function RecentTrades({ engine, market }: { engine: EngineState; market: Market }) {
  const stocks = market === "stocks";
  const rows = stocks ? recentStocks(engine.stocks) : recentCrypto(engine.positions);
  return (
    <section className="card">
      <h3>{stocks ? "Stocks: recent trades" : "Crypto: recent trades"} <span className="hint">{rows.length} latest, {stocks ? "paper" : "pretend money"}</span></h3>
      {rows.length === 0 ? <Empty>{stocks ? "No closed stock trades yet." : "No closed crypto trades yet. They show here a few seconds after a position is sold."}</Empty> : <TradeRows rows={rows} />}
    </section>
  );
}

/** Candles of the held stock's last one-minute bars with entry, stop, target and the last price. */
export function StocksChart({ engine }: { engine: EngineState }) {
  const v = engine.stocks;
  const list = v?.positions ?? [];
  const [pick, setPick] = useState<number | null>(null);
  const sel: StockPosition | undefined = list.find((p) => p.id === pick) ?? list[0];
  const wrap = useRef<HTMLDivElement>(null);
  const W = useBoxWidth(wrap);
  const box = useContext(SizeCtx);
  const H = chartHeight(box, W < 560 ? 220 : 260);
  const body = useMemo(() => (sel ? <Candles p={sel} W={W} H={H} /> : null), [sel, W, H]);
  return (
    <section className="card">
      <h3>
        <span>Stocks: position chart</span>
        {list.length > 1 ? (
          <select value={sel?.id ?? ""} onChange={(e) => setPick(Number(e.target.value))} aria-label="Choose stock position">
            {list.map((p) => <option key={p.id} value={p.id}>{p.symbol} ({p.lane})</option>)}
          </select>
        ) : <span className="hint">{sel ? `${sel.symbol}, 1 minute candles` : "no position yet"}</span>}
      </h3>
      <div ref={wrap} className="chartwrap">
        {sel ? body : <div className="chartbox">When a stock is held, its one minute candles, your entry, your stop and your target show here.</div>}
      </div>
      <div className="legend">
        <span><i className="g dash" />Entry</span>
        <span><i className="r dash" />Stop</span>
        <span><i className="g" />Target</span>
        <span><i className="k" />Last price</span>
      </div>
    </section>
  );
}

function Candles({ p, W, H }: { p: StockPosition; W: number; H: number }) {
  const cs = candlesOf(p.bars);
  if (cs.length === 0) return <div className="chartbox" style={{ height: H }}>Waiting for the first one minute bar of {p.symbol}.</div>;
  const L = 8, R = W < 560 ? 64 : 80, T = 12, B = 22;
  const plotW = W - L - R;
  const levels = [p.stop, ...(p.target ? [p.target] : [])];
  const r = yRange(cs, p.entryPx, levels, "levels");
  const { y, inv } = yScale(r, T, H - B);
  const step = plotW / Math.max(cs.length, 1);
  const cw = Math.max(2, Math.min(14, step * 0.7));
  const x = (i: number) => L + step * (i + 0.5);
  const grid = [0, 1, 2, 3].map((k) => inv(T + ((H - B - T) * k) / 3));
  const last = cs[cs.length - 1];
  const hm = (t: number) => new Date(t).toLocaleTimeString("en-US", { timeZone: "America/New_York", hour: "numeric", minute: "2-digit" });
  const ticks = W < 560 ? [0, cs.length - 1] : [0, Math.floor((cs.length - 1) / 2), cs.length - 1];
  return (
    <svg viewBox={`0 0 ${W} ${H}`} width={W} height={H} className="chart" role="img" aria-label={`One minute candles for ${p.symbol}`}>
      <defs><clipPath id={`sc-${p.id}`}><rect x={L} y={T} width={plotW} height={H - B - T} /></clipPath></defs>
      {grid.map((v, i) => (
        <g key={i}><line x1={L} x2={W - R} y1={y(v)} y2={y(v)} className="grid" /><text x={W - R + 6} y={y(v) + 3} className="tick">{fmtPrice(v, 4)}</text></g>
      ))}
      {ticks.map((i, k) => <text key={k} x={Math.min(W - R - 40, Math.max(L + 40, x(i)))} y={H - 6} className="tick" textAnchor="middle">{hm(cs[i].t)} ET</text>)}
      <g clipPath={`url(#sc-${p.id})`}>
        {cs.map((c, i) => {
          const b = bodyRect(y(c.o), y(c.c));
          return (
            <g key={c.t} className={c.c >= c.o ? "cu" : "cd"}>
              <line x1={x(i)} x2={x(i)} y1={y(c.h)} y2={Math.max(y(c.l), y(c.h) + 1)} />
              <rect x={x(i) - cw / 2} y={b.y} width={cw} height={b.h} />
            </g>
          );
        })}
        <line x1={L} x2={W - R} y1={y(p.entryPx)} y2={y(p.entryPx)} className="entryline" />
        <line x1={L} x2={W - R} y1={y(p.stop)} y2={y(p.stop)} className="sl" />
        {p.target ? <line x1={L} x2={W - R} y1={y(p.target)} y2={y(p.target)} className="tp" /> : null}
        <line x1={L} x2={W - R} y1={y(p.lastPx)} y2={y(p.lastPx)} className="live" />
      </g>
      <text x={W - R + 6} y={y(p.stop) + 4} className="lbl sl">Stop {num(p.stop)}</text>
      {p.target ? <text x={W - R + 6} y={y(p.target) + 4} className="lbl tp">Goal {num(p.target)}</text> : null}
      {Math.abs(y(p.entryPx) - y(p.lastPx)) > 11 && <text x={W - R + 6} y={y(p.entryPx) + 4} className="lbl entryline">Entry {num(p.entryPx)}</text>}
      <text x={W - R + 6} y={y(last.c) + 4} className="lbl live">Now {num(p.lastPx)}</text>
    </svg>
  );
}

/** Stock account: equity, cash, P/L today and total, and a line of the profit from the closed trades. */
export function StocksPnl({ engine }: { engine: EngineState }) {
  const v = engine.stocks;
  if (!v) return <section className="card"><h3>Stocks: P/L and equity</h3><Empty>Stocks has not reported yet.</Empty></section>;
  const pts = pnlSeries(v);
  return (
    <section className="card">
      <h3>Stocks: P/L and equity <span className="hint">paper, net of costs</span></h3>
      <div className="stats4">
        <div><b>{usd(v.equity)}</b><span>Equity</span></div>
        <div><b>{usd(v.cash)}</b><span>Cash{v.unsettled > 0 ? `, ${usd(v.unsettled)} settling` : ""}</span></div>
        <div><b className={cls(v.pnlToday)}>{usd(v.pnlToday, true)}</b><span>P/L today</span></div>
        <div><b className={cls(v.pnlTotal)}>{usd(v.pnlTotal, true)}</b><span>P/L total</span></div>
        <div><b className={cls(v.unrealized)}>{usd(v.unrealized, true)}</b><span>Open now</span></div>
        <div><b>{v.tradesToday}</b><span>Trades today</span></div>
        <div><b>{v.tradesTotal}</b><span>Trades total</span></div>
        <div><b>{pct((v.equity / (v.startCash || 1) - 1) * 100)}</b><span>Since start</span></div>
      </div>
      <PnlLine pts={pts} />
    </section>
  );
}

function PnlLine({ pts }: { pts: number[] }) {
  if (pts.length < 2) return <div className="chartbox" style={{ height: 90 }}>The profit line appears after the second closed trade.</div>;
  const W = 600, H = 100;
  const lo = Math.min(0, ...pts), hi = Math.max(0, ...pts) || 1;
  const X = (i: number) => 6 + (i / (pts.length - 1)) * (W - 12);
  const Y = (v: number) => 8 + (1 - (v - lo) / (hi - lo || 1)) * (H - 16);
  const d = pts.map((p, i) => `${i ? "L" : "M"}${X(i).toFixed(1)},${Y(p).toFixed(1)}`).join(" ");
  const up = pts[pts.length - 1] >= 0;
  return (
    <svg viewBox={`0 0 ${W} ${H}`} className="equity" preserveAspectRatio="none" role="img" aria-label="Profit from closed stock trades">
      <line x1="6" x2={W - 6} y1={Y(0)} y2={Y(0)} className="grid" />
      <path d={d} className={up ? "eqline" : "eqline down"} vectorEffect="non-scaling-stroke" />
    </svg>
  );
}

/** How far the stock lanes are from a fair verdict (20 trades) and from unlocking real money (100 reviewed trades). */
export function StocksLearning({ engine }: { engine: EngineState }) {
  const v: StocksView | null = engine.stocks;
  if (!v) return <section className="card"><h3>Stocks: learning stage</h3><Empty>Stocks has not reported yet.</Empty></section>;
  const rows = stockLearningRows(v);
  const shown = Math.min(v.reviewed, v.reviewTarget);
  return (
    <section className="card">
      <h3>Stocks: learning stage <span className="hint">paper only, pretend money</span></h3>
      <div className="rbar learnbar">
        <span className="rl">Trades you reviewed</span>
        <span className="rt"><i className="ok" style={{ width: `${(shown / Math.max(1, v.reviewTarget)) * 100}%` }} /></span>
        <span className="rc">{shown}/{v.reviewTarget}</span>
      </div>
      <div className="s-help">{v.realLocked}</div>
      <div className="s-help" style={{ marginTop: 8 }}>Trades per lane toward a first fair verdict (20 closed trades):</div>
      <div className="reasons">
        {rows.map((r) => (
          <div className="rbar learnbar" key={r.id}>
            <span className="rl" title={r.name}>{r.name}</span>
            <span className="rt"><i className="ok" style={{ width: `${r.pct}%` }} /></span>
            <span className="rc">{r.trades}</span>
          </div>
        ))}
      </div>
      <div className="s-help">{rows.filter((r) => r.pct >= 100).length} of {rows.length} lanes have enough trades. The average per trade is in Stocks: strategies.</div>
    </section>
  );
}
