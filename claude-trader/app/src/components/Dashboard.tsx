import { memo, useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { sameSlices } from "../widgetSlices";
import { api } from "../source";
import type { Config } from "../types";
import type { EngineState } from "../useEngine";
import { COLS, ROW_GAP, ROW_PX, WIDGETS, arrange, defaultLayout, heightPx, hiddenItems, limitsOf, moveBy, moveTo, parseLayout, resetLayout, sameLayout, setHidden, setSize, setSpan, sizeText, stepSize, widthOf, type Layout, type Shown } from "../layout";
import { stockClock } from "../marketHours";
import { useTakeover } from "../uiPrefs";
import { useVisible } from "../useVisible";
import { SizeCtx } from "./chartBox";
import { RecentTrades, StocksChart, StocksLearning, StocksPnl } from "./MarketWidgets";
import Graph from "./Graph";
import Feed from "./Feed";
import { Watchlist, ShieldCard, SettingsSummary } from "./Widgets";
import { FeesCard, OpenPositions, PerformanceCard, PositionChart } from "./Trading";
import { LearningCard } from "./Learning";
import { LearningStageCard } from "./LearningStage";
import { FunnelCard } from "./Health";
import { LabCard } from "./Lab";
import { ChampionCard } from "./Allocator";
import { openSection } from "../nav";
import { XCommunityCard, ThesisCard, FollowedCard } from "./XMonitor";
import { MarketChip } from "./Market";
import { PatternMemoryCard, TimeTravelCard } from "./MemoryWidgets";
import { StocksBar, StocksLanes, StocksNews, StocksPositions, StocksWatch } from "./Stocks";

const label = (id: string) => WIDGETS.find((w) => w.id === id)?.label ?? id;
const marketOf = (id: string) => WIDGETS.find((w) => w.id === id)?.market;
const MARKET_NAME = { crypto: "Crypto", stocks: "Stocks" } as const;

/** Re-reads the clock every `ms`, and not at all while the window is hidden. */
function useNow(ms: number): number {
  const visible = useVisible();
  const [now, setNow] = useState(Date.now());
  useEffect(() => {
    if (!visible) return;
    setNow(Date.now());
    const t = setInterval(() => setNow(Date.now()), ms);
    return () => clearInterval(t);
  }, [visible, ms]);
  return now;
}

const MarketChipView = memo(MarketChip, (a, b) => a.engine.market === b.engine.market);

const WidgetView = memo(
  function WidgetView({ id, engine, config, openSettings }: { id: string; engine: EngineState; config: Config; openSettings: () => void }) {
    switch (id) {
      case "graph": return <Graph engine={engine} config={config} openSettings={openSettings} />;
      case "feed": return <Feed items={engine.activity} />;
      case "funnel": return <FunnelCard engine={engine} />;
      case "xcommunity": return <XCommunityCard engine={engine} />;
      case "thesis": return <ThesisCard engine={engine} />;
      case "followed": return <FollowedCard engine={engine} />;
      case "watchlist": return <Watchlist rows={engine.watchlist} links={engine.links} />;
      case "positions": return <OpenPositions engine={engine} config={config} />;
      case "shield": return <ShieldCard engine={engine} />;
      case "chart": return <PositionChart engine={engine} />;
      case "learningstage": return <LearningStageCard engine={engine} />;
      case "learning": return <LearningCard engine={engine} />;
      case "champion": return <ChampionCard engine={engine} openSettings={() => openSection("lab")} />;
      case "lab": return <LabCard engine={engine} openSettings={() => openSection("lab")} />;
      case "fees": return <FeesCard lane={engine.stats?.lanes[0]} />;
      case "performance": return <PerformanceCard engine={engine} />;
      case "stocksbar": return <StocksBar engine={engine} config={config} />;
      case "stockspos": return <StocksPositions engine={engine} />;
      case "stockschart": return <StocksChart engine={engine} />;
      case "stockspnl": return <StocksPnl engine={engine} />;
      case "stockslearning": return <StocksLearning engine={engine} />;
      case "recenttrades": return <RecentTrades engine={engine} market="crypto" />;
      case "stockstrades": return <RecentTrades engine={engine} market="stocks" />;
      case "stockslanes": return <StocksLanes engine={engine} />;
      case "stockstimetravel": return <TimeTravelCard engine={engine} />;
      case "stockspatterns": return <PatternMemoryCard engine={engine} />;
      case "stockswatch": return <StocksWatch engine={engine} />;
      case "stocksnews": return <StocksNews engine={engine} />;
      case "settings": return <SettingsSummary config={config} openSettings={openSettings} />;
      default: return null;
    }
  },
  // redraw only when the widget's own parts of the state (or the config) changed; the callbacks always do the same thing
  (a, b) => a.id === b.id && a.config === b.config && sameSlices(a.id, a.engine, b.engine)
);

export default function Dashboard({ engine, config, openSettings }: { engine: EngineState; config: Config; openSettings: () => void }) {
  const [layout, setLayout] = useState<Layout>(defaultLayout());
  const [editing, setEditing] = useState(false);
  const [note, setNote] = useState("");
  const [live, setLive] = useState("");
  const [drag, setDrag] = useState<string | null>(null);
  const [over, setOver] = useState<string | null>(null);
  const loaded = useRef(false);

  useEffect(() => {
    let dead = false;
    api.layoutGet().then((t) => { if (!dead) setLayout(parseLayout(t)); }).catch(() => {}).finally(() => { loaded.current = true; });
    return () => { dead = true; };
  }, []);

  const pending = useRef<string | null>(null);
  const saveTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const saveNow = useCallback(() => {
    saveTimer.current = null;
    const json = pending.current;
    if (json === null) return;
    pending.current = null;
    api.layoutSet(json).then(() => setNote("")).catch(() => setNote("Could not save the layout. It will reset when the app restarts."));
  }, []);
  // leaving the dashboard (or closing) must not lose the last change
  useEffect(() => () => { if (saveTimer.current) { clearTimeout(saveTimer.current); saveNow(); } }, [saveNow]);

  const apply = useCallback((next: Layout, say?: string) => {
    setLayout(next);
    if (say) setLive(say);
    // quick clicks (arrows, drags) save once, in order, 300 ms after the last one
    pending.current = JSON.stringify(next);
    if (saveTimer.current) clearTimeout(saveTimer.current);
    saveTimer.current = setTimeout(saveNow, 300);
  }, [saveNow]);

  const render = (id: string): ReactNode => <WidgetView id={id} engine={engine} config={config} openSettings={openSettings} />;

  const now = useNow(30_000);
  const takeOver = useTakeover();
  const clock = useMemo(() => stockClock(engine.stocks, now), [engine.stocks, now]);
  const stocksOn = engine.stocks?.enabled === true;
  // what is drawn is worked out here from the saved layout: the saved layout itself is never rearranged by the market clock
  const { shown, offered } = useMemo(() => arrange(layout, { stocksOn, stocksClosed: !clock.active, takeOver, stocksExtended: clock.extended }, editing), [layout, stocksOn, clock.active, clock.extended, takeOver, editing]);
  const offeredIds = new Set(offered.map((e) => e.id));
  const hidden = hiddenItems(layout).filter((e) => !offeredIds.has(e.id));
  const isDefault = sameLayout(layout, defaultLayout());
  const rearranged = !editing && stocksOn && !clock.active && takeOver && shown.map((e) => e.id).join() !== layout.items.filter((e) => !e.hidden).map((e) => e.id).join();

  const layoutRef = useRef(layout);
  layoutRef.current = layout;
  const gridRef = useRef<HTMLDivElement>(null);

  const move = (id: string, dir: -1 | 1) => {
    const next = moveBy(layout, id, dir);
    if (next === layout) return;
    const vis = next.items.filter((x) => !x.hidden);
    apply(next, `${label(id)} moved to position ${vis.findIndex((e) => e.id === id) + 1} of ${vis.length}`);
  };
  const resize = (id: string, axis: "w" | "h", dir: -1 | 1) => {
    const next = stepSize(layout, id, axis, dir);
    if (next === layout) return;
    apply(next, `${label(id)} is now ${sizeText(next.items.find((x) => x.id === id)!)}`);
  };

  // dragging the corner handle: columns from the sideways distance, rows from the vertical distance, saved once after the last move
  const startResize = (ev: React.PointerEvent<HTMLElement>, e: Shown) => {
    const grid = gridRef.current;
    const body = (ev.currentTarget.closest(".wcell")?.querySelector(".wbody")) as HTMLElement | null;
    if (!grid || !body) return;
    ev.preventDefault();
    const handle = ev.currentTarget;
    handle.setPointerCapture?.(ev.pointerId);
    const pitch = (grid.clientWidth + ROW_GAP) / COLS;
    const x0 = ev.clientX, y0 = ev.clientY, w0 = widthOf(e), h0 = body.getBoundingClientRect().height;
    let frame = 0;
    let last: { w: number; h: number } | null = null;
    const onMove = (m: PointerEvent) => {
      last = { w: w0 + Math.round((m.clientX - x0) / pitch), h: Math.round((h0 + (m.clientY - y0) + ROW_GAP) / (ROW_PX + ROW_GAP)) };
      if (frame) return;
      frame = requestAnimationFrame(() => {
        frame = 0;
        if (last) apply(setSize(layoutRef.current, e.id, last));
      });
    };
    const onUp = () => {
      handle.removeEventListener("pointermove", onMove);
      handle.removeEventListener("pointerup", onUp);
      handle.removeEventListener("pointercancel", onUp);
      if (frame) cancelAnimationFrame(frame);
      if (last) apply(setSize(layoutRef.current, e.id, last), `${label(e.id)} is now ${sizeText(setSize(layoutRef.current, e.id, last).items.find((x) => x.id === e.id)!)}`);
    };
    handle.addEventListener("pointermove", onMove);
    handle.addEventListener("pointerup", onUp);
    handle.addEventListener("pointercancel", onUp);
  };

  return (
    <>
      <MarketChipView engine={engine} />
      <div className="dash-bar">
        {rearranged && !editing && <span className="dash-help" data-testid="takeover-note">{clock.label}. Crypto widgets are shown first. Your saved order comes back when the market opens.</span>}
        {editing ? (
          <>
            <span className="dash-help">Drag a widget by its handle, or use the arrows. Drag the corner of a widget, or use the size buttons, to change its width and height. Changes are saved as you go. While you edit, the market clock does not rearrange anything.</span>
            <button className="btn ghost" onClick={() => { apply(resetLayout(), "Layout reset to default"); }} disabled={isDefault}>Reset to default</button>
            <button className="btn" onClick={() => setEditing(false)}>Done</button>
          </>
        ) : (
          <button className="btn ghost" onClick={() => setEditing(true)}>Edit layout</button>
        )}
      </div>
      {note && <div className="dash-note" role="alert">{note}</div>}
      <div className="sr-only" role="status" aria-live="polite">{live}</div>

      {editing && hidden.length > 0 && (
        <section className="card dash-hidden" aria-label="Hidden widgets">
          <h3>Hidden widgets <span className="hint">{hidden.length}</span></h3>
          <div className="dash-hidden-list">
            {hidden.map((e) => (
              <div className="dash-hidden-row" key={e.id}>
                <span>{label(e.id)}</span>
                <button className="btn ghost" onClick={() => apply(setHidden(layout, e.id, false), `${label(e.id)} shown`)} aria-label={`Show ${label(e.id)}`}>Show</button>
              </div>
            ))}
          </div>
        </section>
      )}
      {editing && offered.length > 0 && (
        <section className="card dash-hidden" aria-label="Stock widgets, available when Stocks is on" data-testid="stock-picker">
          <h3>Stock widgets <span className="hint">Stocks is off</span></h3>
          <div className="s-help">These appear on the dashboard when you turn Stocks on in the Markets box. Choose which ones you want.</div>
          <div className="dash-hidden-list">
            {offered.map((e) => (
              <div className="dash-hidden-row" key={e.id}>
                <span>{label(e.id)} <span className="hint">{e.hidden ? "not chosen" : "will show"}</span></span>
                <button className="btn ghost" onClick={() => apply(setHidden(layout, e.id, !e.hidden), `${label(e.id)} ${e.hidden ? "will show when Stocks is on" : "hidden"}`)} aria-label={`${e.hidden ? "Choose" : "Remove"} ${label(e.id)}`}>{e.hidden ? "Choose" : "Remove"}</button>
              </div>
            ))}
          </div>
        </section>
      )}

      <div className={`dash-grid${editing ? " editing" : ""}`} ref={gridRef}>
        {shown.map((e, i) => {
          const mk = marketOf(e.id);
          const lim = limitsOf(WIDGETS.find((w) => w.id === e.id));
          const hpx = heightPx(e);
          const w = widthOf(e);
          return (
            <div
              key={e.id}
              className={`wcell ${e.span}${e.dim ? " dim" : ""}${e.muted ? " ext" : ""}${drag === e.id ? " dragging" : ""}${over === e.id && drag && drag !== e.id ? " drop" : ""}`}
              style={{ "--w": w } as React.CSSProperties}
              data-widget={e.id}
              data-market={mk}
              data-dim={e.dim ? "true" : undefined}
              data-extended={e.muted ? "true" : undefined}
              onDragOver={editing ? (ev) => { if (drag) { ev.preventDefault(); setOver(e.id); } } : undefined}
              onDrop={editing ? (ev) => {
                ev.preventDefault();
                if (drag && drag !== e.id) apply(moveTo(layout, drag, e.id), `${label(drag)} moved`);
                setDrag(null);
                setOver(null);
              } : undefined}
            >
              {mk && (
                <div className="wstrip">
                  <span className={`mtag ${mk}`}>{MARKET_NAME[mk]}</span>
                  {e.dim && <span className="mclosed" role="status">{clock.label}</span>}
                  {e.muted && <span className="mext" role="status">Extended hours, {clock.sessionLabel.toLowerCase()}</span>}
                </div>
              )}
              {editing && (
                <div className="wedit" role="group" aria-label={`Edit ${label(e.id)}`}>
                  <span
                    className="whandle"
                    draggable
                    title="Drag to move"
                    aria-hidden="true"
                    onDragStart={(ev) => {
                      setDrag(e.id);
                      ev.dataTransfer.effectAllowed = "move";
                      ev.dataTransfer.setData("text/plain", e.id);
                      const cell = (ev.currentTarget as HTMLElement).closest(".wcell");
                      if (cell) ev.dataTransfer.setDragImage(cell, 20, 20);
                    }}
                    onDragEnd={() => { setDrag(null); setOver(null); }}
                  >
                    <svg width="14" height="18" viewBox="0 0 14 18" fill="currentColor"><circle cx="4" cy="3" r="1.6" /><circle cx="10" cy="3" r="1.6" /><circle cx="4" cy="9" r="1.6" /><circle cx="10" cy="9" r="1.6" /><circle cx="4" cy="15" r="1.6" /><circle cx="10" cy="15" r="1.6" /></svg>
                  </span>
                  <b className="wname">{label(e.id)}</b>
                  <span className="wtools">
                    <button className="wbtn" onClick={() => move(e.id, -1)} disabled={i === 0} aria-label={`Move ${label(e.id)} up`} title="Move up">Up</button>
                    <button className="wbtn" onClick={() => move(e.id, 1)} disabled={i === shown.length - 1} aria-label={`Move ${label(e.id)} down`} title="Move down">Down</button>
                    <span className="wsize" role="group" aria-label={`Size of ${label(e.id)}: ${sizeText(e)}`}>
                      <button className="wbtn" onClick={() => resize(e.id, "w", -1)} disabled={w <= lim.minW} aria-label={`Make ${label(e.id)} narrower`} title="Narrower">W-</button>
                      <span className="wval" aria-hidden="true" title="Width in columns of 12">{w}/{COLS}</span>
                      <button className="wbtn" onClick={() => resize(e.id, "w", 1)} disabled={w >= lim.maxW} aria-label={`Make ${label(e.id)} wider`} title="Wider">W+</button>
                      <button className="wbtn" onClick={() => resize(e.id, "h", -1)} disabled={!e.h || e.h <= lim.minH} aria-label={`Make ${label(e.id)} shorter`} title="Shorter">H-</button>
                      <span className="wval" aria-hidden="true" title="Height in rows">{e.h ? `${e.h} rows` : "auto"}</span>
                      <button className="wbtn" onClick={() => resize(e.id, "h", 1)} disabled={!!e.h && e.h >= lim.maxH} aria-label={`Make ${label(e.id)} taller`} title="Taller">H+</button>
                      <button className="wbtn" onClick={() => apply(setSize(layout, e.id, { h: 0 }), `${label(e.id)} height is automatic`)} disabled={!e.h} aria-label={`Set ${label(e.id)} height to automatic`} title="Automatic height">Auto</button>
                    </span>
                    <button
                      className="wbtn"
                      onClick={() => apply(setSpan(layout, e.id, e.span === "full" ? "half" : "full"), `${label(e.id)} is now ${e.span === "full" ? "half" : "full"} width`)}
                      aria-label={`${label(e.id)} width: ${e.span}. Press to switch to ${e.span === "full" ? "half" : "full"}`}
                      title="Switch between half and full width"
                    >{e.span === "full" ? "Full" : "Half"}</button>
                    <button
                      className="wswitch on"
                      role="switch"
                      aria-checked="true"
                      aria-label={`Show ${label(e.id)}`}
                      title="Hide this widget"
                      onClick={() => apply(setHidden(layout, e.id, true), `${label(e.id)} hidden`)}
                    ><i /></button>
                  </span>
                </div>
              )}
              <SizeCtx.Provider value={hpx}>
                <div className={`wbody${hpx ? " fixed" : ""}`} style={hpx ? ({ "--hpx": `${hpx}px` } as React.CSSProperties) : undefined}>{render(e.id)}</div>
              </SizeCtx.Provider>
              {editing && (
                <div
                  className="wresize"
                  title="Drag to resize"
                  aria-hidden="true"
                  onPointerDown={(ev) => startResize(ev, e)}
                  data-testid={`resize-${e.id}`}
                ><svg width="14" height="14" viewBox="0 0 14 14" fill="none" stroke="currentColor" strokeWidth="1.6"><path d="M12 5L5 12M12 9l-3 3" /></svg></div>
              )}
            </div>
          );
        })}
        {shown.length === 0 && <div className="empty" style={{ gridColumn: "1 / -1" }}>Every widget is hidden. Press Edit layout, then Show, or Reset to default.</div>}
      </div>
    </>
  );
}
