import { useContext, useEffect, useMemo, useRef, useState } from "react";
import { SizeCtx, chartHeight, useBoxWidth } from "./chartBox";
import type { PositionView } from "../types";
import {
  aggregate, bodyRect, candleWidth, DEFAULT_SETTINGS, fmtPrice, INTERVALS, levelSide, parseSettings, pickInterval,
  timeWindow, yRange, yScale, zoomAt, ZOOM_MS,
} from "../chartScale";
import type { ChartSettings, IntervalPick, YMode, ZoomPreset } from "../chartScale";

const KEY = "claude-trader.positionChart.v1";
const loadSettings = (): ChartSettings => {
  try { return parseSettings(localStorage.getItem(KEY)); } catch { return { ...DEFAULT_SETTINGS }; }
};
const saveSettings = (s: ChartSettings) => {
  try { localStorage.setItem(KEY, JSON.stringify(s)); } catch { /* storage blocked: settings last for this session only */ }
};

const sgn = (n: number, d = 4) => `${n > 0 ? "+" : ""}${n.toFixed(d)}`;
const pct = (v: number, base: number) => (base > 0 ? `${sgn((v / base - 1) * 100, 1)}%` : "");
const hms = (t: number) => new Date(t).toLocaleTimeString([], { hour12: false, hour: "2-digit", minute: "2-digit", second: "2-digit" });
const ms = (t: number) => new Date(t).toLocaleTimeString([], { hour12: false, minute: "2-digit", second: "2-digit" });
const ivName = (s: number) => (s >= 60000 ? `${s / 60000}m` : `${s / 1000}s`);

const Y_MODES: [YMode, string, string][] = [
  ["auto", "Auto fit", "Fit the candles and your entry. Stop and targets outside show as arrows at the edge."],
  ["levels", "Include levels", "Show all levels: stop and every target fit on the chart."],
  ["log", "Log scale", "Log scale with every level. Equal % moves look the same size."],
];
const ZOOMS: ZoomPreset[] = ["1m", "5m", "15m", "all"];

interface Level { v: number; cls: string; label: string }

export function PriceChart({ p }: { p: PositionView }) {
  const [set, setSet] = useState<ChartSettings>(loadSettings);
  const [view, setView] = useState<{ span: number | null; end: number | null }>(() => ({ span: ZOOM_MS[set.zoom], end: null }));
  const [hover, setHover] = useState<{ x: number; y: number } | null>(null);
  const wrap = useRef<HTMLDivElement>(null);
  const W = useBoxWidth(wrap, 280, 900);
  const box = useContext(SizeCtx);
  const svgRef = useRef<SVGSVGElement>(null);
  const drag = useRef<{ x: number; end: number; ptrs: Map<number, number>; pinch: number } | null>(null);

  const update = (patch: Partial<ChartSettings>) => setSet((s) => { const n = { ...s, ...patch }; saveSettings(n); return n; });

  const narrow = W < 560;
  const H0 = chartHeight(box, narrow ? 240 : 290, 230), L = 8, R = narrow ? 80 : 104;
  const plotW = W - L - R;

  const ticks = p.ticks;
  const lastTick = ticks.length ? ticks[ticks.length - 1][0] : p.entryTs;
  const dataEnd = p.state === "CLOSED" ? Math.max(lastTick, ...p.exits.map((e) => e.ts)) + 8000 : Math.max(lastTick, p.entryTs) + 5000;
  const dataStart = Math.min(p.entryTs - 45000, ticks.length ? ticks[0][0] : p.entryTs);
  const win = timeWindow(dataStart, dataEnd, view.span, view.end);
  const span = win.end - win.start;
  const step = set.interval === "auto" ? pickInterval(span) : set.interval;

  const cs = useMemo(() => aggregate(ticks.filter(([t]) => t >= win.start - step && t <= win.end), step).filter((c) => c.t + step > win.start), [ticks, win.start, win.end, step]);
  const done = p.tranchesDone;
  const levels: Level[] = [
    { v: p.hardStop, cls: "sl", label: "Stop" },
    { v: p.softStop, cls: "sl soft", label: "Soft stop" },
    ...p.takeProfits.map((v, i) => ({ v, cls: `tp${i < done ? " hit" : ""}`, label: `TP${i + 1}` })),
  ].filter((l) => l.v > 0);
  const live = p.state !== "CLOSED" ? p.currentPrice : 0;
  const r = yRange(live > 0 ? [...cs, { t: win.end, o: live, h: live, l: live, c: live }] : cs, p.entryPrice, levels.map((l) => l.v), set.yMode);
  // levels: inside the range draw a line, outside pin an arrow label at the edge
  const pinned: Record<"above" | "below", Level[]> = { above: [], below: [] };
  const lines: Level[] = [];
  for (const l of levels) {
    const side = levelSide(l.v, r);
    if (side === "in") lines.push(l);
    else pinned[side].push(l);
  }
  pinned.above.sort((a, b) => a.v - b.v);
  pinned.below.sort((a, b) => b.v - a.v);
  const T = 14 + pinned.above.length * 13, B = 24 + pinned.below.length * 13, H = H0 + (T - 14) + (B - 24);
  const { y, inv } = yScale(r, T, H - B);
  const x = (t: number) => L + ((t - win.start) / span) * plotW;
  const tAt = (px: number) => win.start + ((px - L) / plotW) * span;
  const cw = candleWidth(plotW, span, step);

  // wheel zoom (needs a non-passive listener so the page does not scroll)
  const latest = useRef({ win, dataStart, dataEnd, tAt });
  latest.current = { win, dataStart, dataEnd, tAt };
  useEffect(() => {
    const el = svgRef.current;
    if (!el) return;
    const onWheel = (e: WheelEvent) => {
      e.preventDefault();
      const { win: w, tAt: at } = latest.current;
      const px = ((e.clientX - el.getBoundingClientRect().left) / el.clientWidth) * el.viewBox.baseVal.width;
      const z = zoomAt(w.start, w.end, at(px), Math.exp(e.deltaY * (e.ctrlKey ? 0.01 : 0.0015)));
      setView({ span: z.span, end: z.end });
    };
    el.addEventListener("wheel", onWheel, { passive: false });
    return () => el.removeEventListener("wheel", onWheel);
  }, []);

  const toSvg = (e: { clientX: number; clientY: number }) => {
    const el = svgRef.current!;
    const b = el.getBoundingClientRect();
    return { x: ((e.clientX - b.left) / b.width) * W, y: ((e.clientY - b.top) / b.height) * H };
  };
  const onDown = (e: React.PointerEvent<SVGSVGElement>) => {
    (e.target as Element).setPointerCapture?.(e.pointerId);
    const d = drag.current ?? { x: e.clientX, end: win.end, ptrs: new Map(), pinch: 0 };
    d.ptrs.set(e.pointerId, e.clientX);
    d.x = e.clientX;
    d.end = win.end;
    if (d.ptrs.size === 2) { const [a, b] = [...d.ptrs.values()]; d.pinch = Math.abs(a - b); }
    drag.current = d;
  };
  const onMove = (e: React.PointerEvent<SVGSVGElement>) => {
    const pt = toSvg(e);
    setHover(pt.x >= L && pt.x <= W - R && pt.y >= T && pt.y <= H - B ? pt : null);
    const d = drag.current;
    if (!d) return;
    d.ptrs.set(e.pointerId, e.clientX);
    const scale = W / (svgRef.current?.getBoundingClientRect().width || W);
    if (d.ptrs.size >= 2) {
      const [a, b] = [...d.ptrs.values()];
      const dist = Math.abs(a - b);
      if (d.pinch > 10 && dist > 10) {
        const mid = toSvg({ clientX: (a + b) / 2, clientY: e.clientY }).x;
        const z = zoomAt(win.start, win.end, tAt(mid), d.pinch / dist);
        setView({ span: z.span, end: z.end });
      }
      d.pinch = dist;
      return;
    }
    const dx = (e.clientX - d.x) * scale;
    if (Math.abs(dx) < 2) return;
    setView({ span, end: d.end - (dx / plotW) * span });
  };
  const onUp = (e: React.PointerEvent<SVGSVGElement>) => {
    const d = drag.current;
    if (!d) return;
    d.ptrs.delete(e.pointerId);
    if (d.ptrs.size === 0) drag.current = null;
  };

  const reset = () => {
    const n = { ...DEFAULT_SETTINGS };
    saveSettings(n);
    setSet(n);
    setView({ span: ZOOM_MS[n.zoom], end: null });
  };

  const tag = (l: Level) => `${l.label} ${fmtPrice(l.v)}${narrow ? "" : ` (${pct(l.v, p.entryPrice)})`}`;
  const gridVals = Array.from({ length: 4 }, (_, i) => (r.log ? inv(T + ((H - B - T) * (i + 0.5)) / 4) : r.lo + ((r.hi - r.lo) * (i + 0.5)) / 4));

  const hv = hover && { t: tAt(hover.x), v: inv(hover.y) };
  const boxW = 132;

  return (
    <div className="chartwrap pchart" ref={wrap}>
      <div className="pcctl" role="toolbar" aria-label="Chart controls">
        <div className="seg" role="group" aria-label="Y scale">
          {Y_MODES.map(([m, label, tip]) => (
            <button key={m} className={set.yMode === m ? "on" : ""} aria-pressed={set.yMode === m} title={tip} onClick={() => update({ yMode: m })}>{label}</button>
          ))}
        </div>
        <div className="seg" role="group" aria-label="Time zoom">
          {ZOOMS.map((z) => (
            <button key={z} className={set.zoom === z && view.end == null && view.span === ZOOM_MS[z] ? "on" : ""} aria-pressed={set.zoom === z} onClick={() => { update({ zoom: z }); setView({ span: ZOOM_MS[z], end: null }); }}>{z === "all" ? "All" : z}</button>
          ))}
        </div>
        <div className="seg" role="group" aria-label="Candle size">
          <button className={set.interval === "auto" ? "on" : ""} aria-pressed={set.interval === "auto"} title="Pick a size that gives 30 to 80 candles" onClick={() => update({ interval: "auto" })}>Auto</button>
          {INTERVALS.map((s) => (
            <button key={s} className={set.interval === s ? "on" : ""} aria-pressed={set.interval === s} onClick={() => update({ interval: s as IntervalPick })}>{ivName(s)}</button>
          ))}
        </div>
        <button className="pcreset" onClick={reset} title="Back to the default view and settings">Reset</button>
      </div>
      <svg
        ref={svgRef} viewBox={`0 0 ${W} ${H}`} width={W} height={H} className="chart" role="img" aria-label={`Price chart for ${p.symbol}`}
        onPointerDown={onDown} onPointerMove={onMove} onPointerUp={onUp} onPointerCancel={onUp} onPointerLeave={(e) => { setHover(null); onUp(e); }}
        onDoubleClick={reset}
      >
        <defs>
          <clipPath id={`pc-clip-${p.id}`}><rect x={L} y={T} width={plotW} height={H - B - T} /></clipPath>
        </defs>
        {gridVals.map((v, i) => (
          <g key={i}>
            <line x1={L} x2={W - R} y1={y(v)} y2={y(v)} className="grid" />
            <text x={W - R + 6} y={y(v) + 3} className="tick">{fmtPrice(v, 3)}</text>
          </g>
        ))}
        {Array.from({ length: narrow ? 3 : 5 }, (_, i) => {
          const t = win.start + (span * i) / (narrow ? 2 : 4);
          return <text key={i} x={Math.min(W - R - 16, Math.max(L + 16, x(t)))} y={H - 6} className="tick" textAnchor="middle">{ms(t)}</text>;
        })}
        <g clipPath={`url(#pc-clip-${p.id})`}>
          {cs.map((c) => {
            const up = c.c >= c.o;
            const cx = x(c.t + step / 2);
            const b = bodyRect(y(c.o), y(c.c));
            return (
              <g key={c.t} className={up ? "cu" : "cd"}>
                <line x1={cx} x2={cx} y1={y(c.h)} y2={Math.max(y(c.l), y(c.h) + 1)} />
                <rect x={cx - cw / 2} y={b.y} width={cw} height={b.h} />
              </g>
            );
          })}
          {lines.map((l) => <line key={l.label} x1={L} x2={W - R} y1={y(l.v)} y2={y(l.v)} className={l.cls} />)}
          <line x1={L} x2={W - R} y1={y(p.entryPrice)} y2={y(p.entryPrice)} className="entryline" />
          {live > 0 && <line x1={L} x2={W - R} y1={y(live)} y2={y(live)} className="live" />}
          {p.entryTs >= win.start && p.entryTs <= win.end && (
            <g className="entrymark">
              <polygon points={`${x(p.entryTs)},${y(p.entryPrice) - 2} ${x(p.entryTs) - 7},${y(p.entryPrice) + 12} ${x(p.entryTs) + 7},${y(p.entryPrice) + 12}`} />
              <text x={x(p.entryTs)} y={y(p.entryPrice) + 25} textAnchor="middle">BUY</text>
            </g>
          )}
          {p.exits.filter((e) => e.ts >= win.start && e.ts <= win.end).map((e, i) => (
            <g key={i} className="exitmark">
              <polygon points={`${x(e.ts)},${y(e.price) + 2} ${x(e.ts) - 7},${y(e.price) - 12} ${x(e.ts) + 7},${y(e.price) - 12}`} />
              <text x={x(e.ts)} y={y(e.price) - 16} textAnchor="middle">{e.reason.replace("take-profit-", "TP")}</text>
            </g>
          ))}
        </g>
        {lines.filter((l) => !l.cls.includes("soft")).map((l) => (
          <text key={l.label} x={W - R + 6} y={y(l.v) + 4} className={`lbl ${l.cls}`} display={live > 0 && Math.abs(y(l.v) - y(live)) < 11 ? "none" : undefined}>{l.label} {fmtPrice(l.v)}</text>
        ))}
        <text x={W - R + 6} y={y(p.entryPrice) + 4} className="lbl entryline" display={live > 0 && Math.abs(y(p.entryPrice) - y(live)) < 11 ? "none" : undefined}>Entry {fmtPrice(p.entryPrice)}</text>
        {live > 0 && <text x={W - R + 6} y={y(live) + 4} className="lbl live">Now {fmtPrice(live)}</text>}
        {pinned.above.map((l, i) => (
          <text key={l.label} x={L + 4} y={T - 6 - i * 13} className={`lbl pin ${l.cls}`}>{"▲"} {tag(l)}</text>
        ))}
        {pinned.below.map((l, i) => (
          <text key={l.label} x={L + 4} y={H - B + 12 + i * 13} className={`lbl pin ${l.cls}`}>{"▼"} {tag(l)}</text>
        ))}
        {hv && hover && (
          <g className="xhair" pointerEvents="none">
            <line x1={hover.x} x2={hover.x} y1={T} y2={H - B} />
            <line x1={L} x2={W - R} y1={hover.y} y2={hover.y} />
            {(() => {
              const bx = hover.x + 10 + boxW > W - R ? hover.x - 10 - boxW : hover.x + 10;
              const by = Math.min(H - B - 46, Math.max(T, hover.y - 50));
              return (
                <g transform={`translate(${bx},${by})`}>
                  <rect width={boxW} height={46} rx={6} />
                  <text x={8} y={14}>{fmtPrice(hv.v)}</text>
                  <text x={8} y={28} className={hv.v >= p.entryPrice ? "up" : "dn"}>{pct(hv.v, p.entryPrice)} from entry</text>
                  <text x={8} y={41}>{hms(hv.t)}</text>
                </g>
              );
            })()}
          </g>
        )}
      </svg>
      <div className="chartnote">
        {p.state === "CLOSED" ? `Closed: ${p.exitReason}. Net ${sgn(p.pnlSol)} SOL (${sgn(p.pnlPct, 1)}%). ` : `Net ${sgn(p.pnlSol)} SOL (${sgn(p.pnlPct, 1)}%) if sold now, after all fees. `}
        {`${cs.length} candles of ${ivName(step)}. Scroll or pinch to zoom, drag to move, double click to reset.`}
      </div>
    </div>
  );
}
