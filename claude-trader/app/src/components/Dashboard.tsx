import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import { api } from "../source";
import type { Config } from "../types";
import type { EngineState } from "../useEngine";
import { WIDGETS, defaultLayout, hiddenItems, moveBy, moveTo, parseLayout, resetLayout, sameLayout, setHidden, setSpan, visible, type Layout } from "../layout";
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

const label = (id: string) => WIDGETS.find((w) => w.id === id)?.label ?? id;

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

  const apply = useCallback((next: Layout, say?: string) => {
    setLayout(next);
    if (say) setLive(say);
    api.layoutSet(JSON.stringify(next)).then(() => setNote("")).catch(() => setNote("Could not save the layout. It will reset when the app restarts."));
  }, []);

  const render = (id: string): ReactNode => {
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
      case "settings": return <SettingsSummary config={config} openSettings={openSettings} />;
      default: return null;
    }
  };

  const shown = visible(layout);
  const hidden = hiddenItems(layout);
  const isDefault = sameLayout(layout, defaultLayout());

  const move = (id: string, dir: -1 | 1) => {
    const next = moveBy(layout, id, dir);
    if (next === layout) return;
    const pos = visible(next).findIndex((e) => e.id === id) + 1;
    apply(next, `${label(id)} moved to position ${pos} of ${visible(next).length}`);
  };

  return (
    <>
      <MarketChip engine={engine} />
      <div className="dash-bar">
        {editing ? (
          <>
            <span className="dash-help">Drag a widget by its handle, or use the arrows. Changes are saved as you go.</span>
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

      <div className={`dash-grid${editing ? " editing" : ""}`}>
        {shown.map((e, i) => (
          <div
            key={e.id}
            className={`wcell ${e.span}${drag === e.id ? " dragging" : ""}${over === e.id && drag && drag !== e.id ? " drop" : ""}`}
            data-widget={e.id}
            onDragOver={editing ? (ev) => { if (drag) { ev.preventDefault(); setOver(e.id); } } : undefined}
            onDrop={editing ? (ev) => {
              ev.preventDefault();
              if (drag && drag !== e.id) apply(moveTo(layout, drag, e.id), `${label(drag)} moved`);
              setDrag(null);
              setOver(null);
            } : undefined}
          >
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
            <div className="wbody">{render(e.id)}</div>
          </div>
        ))}
        {shown.length === 0 && <div className="empty" style={{ gridColumn: "1 / -1" }}>Every widget is hidden. Press Edit layout, then Show, or Reset to default.</div>}
      </div>
    </>
  );
}
