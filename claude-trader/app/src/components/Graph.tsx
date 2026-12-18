import type { CSSProperties } from "react";
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { useVisible } from "../useVisible";
import { AGENTS, BOT_ICON, CX, CY, HUES } from "../agents";
import type { AgentDef } from "../agents";
import type { EngineState } from "../useEngine";
import type { AgentId, Config, Pulse } from "../types";
import { flatten } from "../settingsMeta";
import { FeedHealthLine } from "./Health";
import { openSection } from "../nav";
import { XPanel } from "./XMonitor";
import { STAGE_H, STOCK_HUB, STOCK_NODES, stockGlow, stockNodeStates, type StockNodeDef, type StockNodeId, type StockNodeState } from "../stockAgents";
import { stockClock } from "../marketHours";
import type { StocksView } from "../types";

const W = 1000;
const H = STAGE_H;
const BOT: AgentId = "claude-bot";

function pos(id: AgentId) {
  if (id === BOT) return { x: CX, y: CY };
  const a = AGENTS.find((x) => x.id === id)!;
  return { x: a.x, y: a.y };
}

/** Stops a spoke line short of the node box and the central orb so lines do not run under the cards. */
function trim(from: { x: number; y: number }, to: { x: number; y: number }) {
  return { x1: from.x, y1: from.y, x2: to.x, y2: to.y };
}

function PulseLines({ pulse }: { pulse: Pulse }) {
  // from node -> center (0 to 0.7s), then center -> to node (0.7 to 1.4s)
  const a = pos(pulse.from);
  const c = pos(BOT);
  const b = pos(pulse.to);
  const leg = (p: { x: number; y: number }, q: { x: number; y: number }, begin: number) => (
    <g key={`${p.x}-${q.x}-${begin}`}>
      <line className="spoke-pulse" {...trim(p, q)} style={{ animationDelay: `${begin}s` }} />
      <circle className="dot" r="5" opacity="0">
        <animateMotion dur="0.7s" begin={`${begin}s`} fill="freeze" path={`M ${p.x} ${p.y} L ${q.x} ${q.y}`} />
        <animate attributeName="opacity" values="0;1;1;0" keyTimes="0;0.1;0.9;1" dur="0.7s" begin={`${begin}s`} fill="freeze" />
      </circle>
    </g>
  );
  return (
    <>
      {leg(a, c, 0)}
      {leg(c, b, 0.7)}
    </>
  );
}

function Node({ def, state, selected, glow, onClick }: { def: AgentDef; state?: { color: string; line: string }; selected: boolean; glow: boolean; onClick: () => void }) {
  const color = state?.color ?? "grey";
  return (
    <button className={`node ${selected ? "selected" : ""} ${glow ? "glow" : ""}`} style={{ left: def.x, top: def.y, "--ac": `var(--c-${HUES[def.id]})` } as CSSProperties} onClick={onClick} aria-label={`${def.name}: open details`}>
      <span className="ico">{def.icon}</span>
      <span className="txt">
        <span className="nm"><span className={`sdot ${color}`} />{def.name}</span>
        <span className="st" style={{ display: "block" }}>{state?.line ?? "Idle"}</span>
      </span>
    </button>
  );
}

function StockNode({ def, state, selected, glow, onClick }: { def: StockNodeDef; state: StockNodeState; selected: boolean; glow: boolean; onClick: () => void }) {
  return (
    <button className={`node stk ${state.dim ? "dim" : ""} ${selected ? "selected" : ""} ${glow ? "glow" : ""}`} style={{ left: def.x, top: def.y }} onClick={onClick} aria-label={`${def.name}: open details`}>
      <span className="ico"><span className="stkico" aria-hidden="true">$</span></span>
      <span className="txt">
        <span className="nm"><span className={`sdot ${state.dot}`} />{def.name}</span>
        <span className="st" style={{ display: "block" }}>{state.line || "Idle"}</span>
      </span>
    </button>
  );
}

export default function Graph({ engine, config, openSettings }: { engine: EngineState; config: Config; openSettings: () => void }) {
  const wrap = useRef<HTMLDivElement>(null);
  const [scale, setScale] = useState(1);
  const [selected, setSelected] = useState<string | null>(null);
  const [glowing, setGlowing] = useState<Set<AgentId>>(new Set());

  useLayoutEffect(() => {
    const el = wrap.current;
    if (!el) return;
    const update = () => setScale(el.clientWidth / W);
    update();
    const ro = new ResizeObserver(update);
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  const latest = engine.pulses[engine.pulses.length - 1];
  const visible = useVisible();
  useEffect(() => {
    if (!latest || !visible) return;
    setGlowing(new Set([latest.from, BOT]));
    const t1 = setTimeout(() => setGlowing(new Set([BOT, latest.to])), 700);
    const t2 = setTimeout(() => setGlowing(new Set()), 1500);
    return () => {
      clearTimeout(t1);
      clearTimeout(t2);
    };
  }, [latest?.id, visible]);

  const def = selected && selected !== BOT ? AGENTS.find((a) => a.id === selected) : undefined;

  // the stock side: nodes worked out from the stocks state, lit by real changes between two states
  const sv: StocksView | null = engine.stocks;
  const clock = stockClock(sv, Date.now());
  const stockStates = useMemo(() => stockNodeStates(sv, clock.active, clock.label), [sv, clock.active, clock.label]);
  const prevStocks = useRef<StocksView | null>(null);
  const [stockLit, setStockLit] = useState<{ key: number; ids: StockNodeId[] }>({ key: 0, ids: [] });
  useEffect(() => {
    const ids = stockGlow(prevStocks.current, sv);
    prevStocks.current = sv;
    if (!ids.length || !visible) return;
    setStockLit((s) => ({ key: s.key + 1, ids }));
    const t = setTimeout(() => setStockLit((s) => ({ ...s, ids: [] })), 1500);
    return () => clearTimeout(t);
  }, [sv, visible]);
  const stockDef = selected ? STOCK_NODES.find((n) => n.id === selected) : undefined;
  const hubDim = !sv?.enabled || !clock.active;

  return (
    <div className="graph-wrap" ref={wrap} style={{ height: H * scale }}>
      <div className="stage" style={{ transform: `scale(${scale})` }}>
        <svg className="lines" viewBox={`0 0 ${W} ${H}`}>
          {AGENTS.map((a) => (
            <line key={a.id} className="spoke" x1={CX} y1={CY} x2={a.x} y2={a.y} />
          ))}
          {latest && visible && <PulseLines key={latest.id} pulse={latest} />}
          <line className="divider" x1="20" x2="980" y1="520" y2="520" />
          <line className={`spoke stk ${hubDim ? "dim" : ""}`} x1={CX} y1={CY} x2={STOCK_HUB.x} y2={STOCK_HUB.y} />
          {STOCK_NODES.map((n) => <line key={n.id} className={`spoke stk ${stockStates[n.id].dim ? "dim" : ""}`} x1={STOCK_HUB.x} y1={STOCK_HUB.y} x2={n.x} y2={n.y} />)}
          {stockLit.ids.length > 0 && visible && (
            <g key={stockLit.key}>
              <line className="spoke-pulse stk" x1={CX} y1={CY} x2={STOCK_HUB.x} y2={STOCK_HUB.y} />
              {stockLit.ids.map((id) => { const n = STOCK_NODES.find((x) => x.id === id)!; return <line key={id} className="spoke-pulse stk" x1={STOCK_HUB.x} y1={STOCK_HUB.y} x2={n.x} y2={n.y} style={{ animationDelay: "0.35s" }} />; })}
            </g>
          )}
        </svg>
        <span className="gtag crypto" style={{ left: 20, top: 14 }}>Crypto</span>
        <span className="gtag stocks" style={{ left: 20, top: 534 }}>Stocks</span>
        <div className={`stkhub ${hubDim ? "dim" : ""} ${stockLit.ids.length ? "glow" : ""}`} style={{ left: STOCK_HUB.x, top: STOCK_HUB.y }} data-testid="stock-hub">
          <b>Stock desk</b>
          <span>{sv?.enabled ? clock.label : "Stocks is off"}</span>
        </div>
        <button className={`center ${glowing.has(BOT) ? "glow" : ""} ${selected === BOT ? "selected" : ""}`} onClick={() => setSelected(selected === BOT ? null : BOT)} aria-label="Claude Trader: open details">
          <span className="orb">{BOT_ICON}</span>
          <span className="cap" style={{ display: "block" }}>Claude Trader</span>
        </button>
        {STOCK_NODES.map((n) => (
          <StockNode key={n.id} def={n} state={stockStates[n.id]} selected={selected === n.id} glow={stockLit.ids.includes(n.id)} onClick={() => setSelected(selected === n.id ? null : n.id)} />
        ))}
        {AGENTS.map((a) => (
          <Node key={a.id} def={a} state={engine.agents[a.id]} selected={selected === a.id} glow={glowing.has(a.id)} onClick={() => setSelected(selected === a.id ? null : a.id)} />
        ))}
      </div>
      {selected && (
        <aside className="panel" style={{ transformOrigin: "top right" }}>
          <div className="hd">
            <h3>{selected === BOT ? "Claude Trader" : def?.name ?? stockDef?.name}</h3>
            <button className="close" onClick={() => setSelected(null)} aria-label="Close panel">x</button>
          </div>
          {selected === BOT ? (
            <p className="role">The hub. Every handoff between agents passes through here. It runs in paper mode: nothing real is bought or sold.</p>
          ) : def ? (
            <PanelBody def={def} engine={engine} config={config} openSettings={openSettings} />
          ) : stockDef ? (
            <>
              <p className="role">{stockDef.role}</p>
              <h4>Right now</h4>
              <div className="task">{stockStates[stockDef.id].line || "Idle"}</div>
              <p className="role">Stocks use pretend money only. {clock.label}.</p>
              <button className="linkbtn" onClick={() => openSection("stocks")}>Open the Stocks settings</button>
            </>
          ) : null}
        </aside>
      )}
    </div>
  );
}

function PanelBody({ def, engine, config, openSettings }: { def: AgentDef; engine: EngineState; config: Config; openSettings: () => void }) {
  const st = engine.agents[def.id];
  const decisions = engine.decisions[def.id] ?? [];
  const rows = flatten(config as unknown as Record<string, unknown>).filter((r) => def.settingsPrefix.includes(r.section));
  return (
    <>
      <p className="role">{def.role}</p>
      <h4>Current task</h4>
      <div className="task">{st?.line ?? "Idle"}</div>
      {def.id === "memecoin-monitor" && (
        <>
          <h4>Buy/sell data health</h4>
          <FeedHealthLine feed={engine.feed} />
        </>
      )}
      {(def.id === "x-monitor" || def.id === "thesis-finder") && <XPanel x={engine.xmon} which={def.id} />}
      <h4>Last 10 decisions</h4>
      {decisions.length === 0 ? (
        <div className="empty">No decisions yet.</div>
      ) : (
        decisions.map((d, i) => (
          <div className="kv" key={i}>
            <span>{new Date(d.ts).toLocaleTimeString()}</span>
            <span>{d.text}</span>
          </div>
        ))
      )}
      <h4>Settings</h4>
      {def.note && <p className="role" style={{ marginBottom: 6 }}>{def.note}</p>}
      {rows.length === 0 ? (
        <div className="empty">No settings for this agent yet.</div>
      ) : (
        rows.slice(0, 8).map((r) => (
          <div className="kv" key={r.display}>
            <span>{r.meta?.label ?? r.display}</span>
            <span>{typeof r.value === "boolean" ? (r.value ? "On" : "Off") : String(r.value)}</span>
          </div>
        ))
      )}
      {rows.length > 8 && <p className="role">and {rows.length - 8} more.</p>}
      <button className="linkbtn" onClick={openSettings}>Open all settings</button>
    </>
  );
}
