import { useEffect, useMemo, useState } from "react";
import type { ReactNode } from "react";
import { api } from "../source";
import type { Config } from "../types";
import type { EngineState } from "../useEngine";
import { SECTIONS, flatten } from "../settingsMeta";
import type { Row } from "../settingsMeta";
import { ADV_SECTIONS, advancedRows, laneDefs, laneRows, sharedStrategyRows } from "../settingsLayout";
import type { LaneDef } from "../settingsLayout";
import type { Jump } from "./SimpleSettings";
import { Connections, FillPreset, Recording, Section, SettingRow, StartupBrowser } from "./settingsParts";
import { ExploreSettings, AllocatorSettings } from "./Allocator";
import { LabSettings, TraderPresets } from "./Lab";
import { RulesSettings } from "./Learning";
import { XMonitorSettings } from "./XMonitor";
import { LearningModeAdvanced } from "./LearningStage";

// ------------------------------------------------------------------ reset to recommended

type Ctx = { engine: EngineState };

const err = (e: unknown) => String(e instanceof Error ? e.message : e);

/**
 * "Reset to recommended" for each section. Most numbers come from config.json and are always the recommended ones;
 * only the controls that can be changed from this screen are put back. The answer says what was changed.
 */
const RESETS: Record<string, (c: Ctx) => Promise<string>> = {
  buying: async () => "Nothing to reset here. These values come from config.json and are already the recommended ones.",
  selling: async () => "Nothing to reset here. These values come from config.json and are already the recommended ones.",
  risk: async () => {
    await api.setPaperFill({ preset: "realistic" });
    return "Paper fills are back on Realistic. The limits and fees come from config.json and are already the recommended ones.";
  },
  strategies: async ({ engine }) => {
    const off = (engine.lanes?.lanes ?? []).filter((l) => l.switchable && !l.on);
    for (const l of off) await api.learning(`lane-set:${l.lane}:on`);
    return off.length ? `Switched on ${off.length} lane${off.length === 1 ? "" : "s"}. Lane settings come from config.json and are already the recommended ones.` : "Every lane is already on.";
  },
  learning: async () => {
    await api.learning("alloc-set:enabled:on");
    await api.learning("alloc-set:floor:5");
    await api.learning("alloc-set:min:30");
    await api.learning("alloc-set:halfLife:0");
    await api.learning("explore-set:on");
    return "The allocator and the exploration budget are back on their recommended values (on, 5% floor, 30 trades).";
  },
  xmon: async () => {
    const s = await api.getXmonSettings();
    await api.setXmonSettings({ ...s, minGapSecs: 8, maxGapSecs: 15, maxLoadsPerHour: 120, cacheMinutes: 30 });
    return "X pacing is back to 8 to 15 seconds between pages, 120 pages an hour, 30 minutes of cache. Weights come from config.json.";
  },
  browser: async () => {
    await api.setRecorder({ enabled: true, retentionDays: 14, maxMegabytes: 2000 });
    await api.setFeedMode(false);
    const st = await api.getStartup();
    await api.setStartup({ openChrome: true, pages: { ...st.pages, dexscreenerHeld: true }, closeTabOnClose: true, keepAwake: true, closeIdleTabs: true, xTabIdleMin: 3, pageIdleMin: 10 });
    return "Recording (14 days, 2000 MB), one data line per coin, and the Chrome tab options are back to the recommended values. Reload this page to see them.";
  },
  lab: async () => "Nothing to reset here. These are tools, not settings.",
};

function ResetBar({ id, ctx }: { id: string; ctx: Ctx }) {
  const [msg, setMsg] = useState<{ ok: boolean; text: string } | null>(null);
  const [busy, setBusy] = useState(false);
  const go = async () => {
    setBusy(true);
    try {
      setMsg({ ok: true, text: await RESETS[id](ctx) });
    } catch (e) {
      setMsg({ ok: false, text: err(e) });
    }
    setBusy(false);
  };
  return (
    <div className="resetbar">
      <button className="btn ghost small" onClick={go} disabled={busy} data-testid={`reset-${id}`}>Reset to recommended</button>
      {msg && <span className={`reset-msg ${msg.ok ? "" : "neg"}`} role="status">{msg.text}</span>}
    </div>
  );
}

// ------------------------------------------------------------------ rows

function RowGroup({ keys, rows }: { keys: string[]; rows: Row[] }) {
  return (
    <>
      {keys.map((k) => {
        const sec = SECTIONS.find((s) => s.key === k);
        const sr = rows.filter((r) => r.section === k);
        if (!sr.length) return null;
        return (
          <div key={k}>
            <p className="acc-blurb"><b>{sec?.title ?? k}.</b> {sec?.blurb}</p>
            <div className="set-list">
              {sr.map((r) => <SettingRow key={r.display} row={r} />)}
            </div>
          </div>
        );
      })}
    </>
  );
}

// ------------------------------------------------------------------ strategies

function StatusCell({ on, paused, open, known }: { on: boolean; paused: string; open: number; known: boolean }) {
  if (!known) return <span className="chip checking">waiting</span>;
  if (!on) return <span className="chip checking">off</span>;
  if (paused) return <span className="chip blocked" title={paused}>paused</span>;
  return <span className="chip picked">on{open > 0 ? `, ${open} open` : ""}</span>;
}

function StrategiesTable({ config, engine, rows, jump }: { config: Config; engine: EngineState; rows: Row[]; jump: Jump | null }) {
  const defs = useMemo(() => laneDefs(config as unknown as Record<string, unknown>), [config]);
  const live = engine.lanes?.lanes ?? [];
  const [openLane, setOpenLane] = useState<string | null>(null);
  const [note, setNote] = useState("");
  useEffect(() => {
    if (jump?.lane) setOpenLane(jump.lane);
  }, [jump]);
  const send = async (cmd: string) => {
    try {
      setNote(await api.learning(cmd));
    } catch (e) {
      setNote(`Could not send: ${err(e)}`);
    }
  };
  const known = new Set(defs.map((d) => d.style));
  const items: { style: string; def?: LaneDef }[] = [...defs.map((d) => ({ style: d.style, def: d })), ...live.filter((l) => !known.has(l.lane) && l.switchable).map((l) => ({ style: l.lane }))];
  return (
    <div data-anchor="strategies" data-testid="strategies-table">
      <table className="lane-table">
        <thead>
          <tr><th>Lane</th><th>On</th><th>Status</th><th className="num">Trades</th></tr>
        </thead>
        <tbody>
          {items.map(({ style, def }) => {
            const l = live.find((x) => x.lane === style);
            const isOpen = openLane === style;
            const params = def ? laneRows(def, rows) : [];
            return (
              <FragmentRows key={style}>
                <tr className={isOpen ? "open" : ""} data-anchor={`lane-${style}`}>
                  <td>
                    <button className="lane-name" aria-expanded={isOpen} onClick={() => setOpenLane(isOpen ? null : style)}>
                      <span className="chev" aria-hidden="true">&#9656;</span> {l?.name ?? style}
                    </button>
                  </td>
                  <td>
                    <label className="switch" title={l && !l.switchable ? "This lane is always on" : `Switch ${l?.name ?? style} ${l?.on ? "off" : "on"}`}>
                      <input type="checkbox" role="switch" aria-label={`${l?.name ?? style} on or off`} checked={l ? l.on : true} disabled={!l || !l.switchable} onChange={(e) => send(`lane-set:${style}:${e.target.checked ? "on" : "off"}`)} />
                      <span className="track" aria-hidden="true" />
                    </label>
                  </td>
                  <td>
                    <StatusCell on={l?.on ?? true} paused={l?.paused ?? ""} open={l?.open ?? 0} known={!!l} />
                    {l?.paused && <button className="btn small" style={{ marginLeft: 6 }} onClick={() => send(`lane-resume:${style}`)}>Resume</button>}
                  </td>
                  <td className="num">{l ? l.board.trades : "0"}</td>
                </tr>
                {isOpen && (
                  <tr className="lane-detail">
                    <td colSpan={4}>
                      {l?.paused && <p className="note">Paused by itself: {l.paused}</p>}
                      {params.length === 0 ? (
                        <p className="note">{style === "momentum" ? "Momentum uses the Buying rules and the Selling rules above." : "This lane has no separate numbers. It uses the shared rules."}</p>
                      ) : (
                        <div className="set-list">{params.map((r) => <SettingRow key={r.display} row={r} />)}</div>
                      )}
                    </td>
                  </tr>
                )}
              </FragmentRows>
            );
          })}
        </tbody>
      </table>
      <p className="note">A lane whose 95% range is fully below 0 after {engine.lanes?.minTrades ?? 30} trades is paused by itself. Press Resume to try it again.</p>
      {note && <p className="hint-saved">{note}</p>}
    </div>
  );
}

function FragmentRows({ children }: { children: ReactNode }) {
  return <>{children}</>;
}

function Shared({ rows, defs }: { rows: Row[]; defs: LaneDef[] }) {
  const [open, setOpen] = useState(false);
  const shared = sharedStrategyRows(rows, defs);
  if (!shared.length) return null;
  return (
    <div className="s-disc" data-anchor="sharedlane">
      <button className="s-disc-head" aria-expanded={open} onClick={() => setOpen(!open)}>
        <span>Settings shared by all lanes</span>
        <span className="sum">{shared.length} values</span>
        <span className="chev" aria-hidden="true">&#9656;</span>
      </button>
      {open && <div className="set-list">{shared.map((r) => <SettingRow key={r.display} row={r} />)}</div>}
    </div>
  );
}

// ------------------------------------------------------------------ page

export default function AdvancedSettings({ config, engine, onConfig, open, toggle, jump }: { config: Config; engine: EngineState; onConfig: (c: Config) => void; open: string[]; toggle: (id: string) => void; jump: Jump | null }) {
  const all = useMemo(() => flatten(config as unknown as Record<string, unknown>), [config]);
  const rows = useMemo(() => advancedRows(all), [all]);
  const laneParams = useMemo(() => all, [all]);
  const defs = useMemo(() => laneDefs(config as unknown as Record<string, unknown>), [config]);
  const ctx: Ctx = { engine };
  const sum = (id: string) => ADV_SECTIONS.find((s) => s.id === id)!;
  const sec = (id: string, children: ReactNode) => (
    <Section key={id} id={id} title={sum(id).title} summary={sum(id).summary} open={open.includes(id)} toggle={() => toggle(id)}>
      <p className="acc-blurb">{sum(id).blurb}</p>
      <ResetBar id={id} ctx={ctx} />
      {children}
    </Section>
  );
  return (
    <div data-testid="advanced-settings">
      {sec("buying", <RowGroup keys={["feed", "observation", "entry", "filters"]} rows={rows} />)}
      {sec("selling", <RowGroup keys={["exits", "slicing"]} rows={rows} />)}
      {sec("risk", (
        <>
          <div data-anchor="fillpreset"><FillPreset config={config} onApplied={onConfig} engine={engine} /></div>
          <RowGroup keys={["risk", "paper", "fees", "paperFill"]} rows={rows} />
        </>
      ))}
      {sec("strategies", (
        <>
          <StrategiesTable config={config} engine={engine} rows={laneParams} jump={jump} />
          <Shared rows={laneParams} defs={defs} />
          <div data-anchor="presets"><TraderPresets engine={engine} send={(c) => { api.learning(c).catch(() => {}); }} /></div>
        </>
      ))}
      {sec("learning", (
        <>
          <RowGroup keys={["learning", "marketMode"]} rows={rows} />
          <div className="acc-pad" data-anchor="allocator"><AllocatorSettings engine={engine} /></div>
          <div className="acc-pad" data-anchor="explore"><ExploreSettings engine={engine} hideTarget /></div>
          <div className="acc-pad"><p className="acc-blurb"><b>Learning mode.</b> Starts loose to learn fast, then gets pickier as it learns. Paper only.</p><LearningModeAdvanced engine={engine} /></div>
          <div data-anchor="rules"><RulesSettings engine={engine} /></div>
        </>
      ))}
      {sec("xmon", (
        <div data-anchor="xmon">
          <XMonitorSettings engine={engine} hideFollowed />
          <p className="acc-blurb"><b>Scoring weights and limits.</b> These are starting guesses from research, not measured values. The journal logs every part so they can be tuned later.</p>
          <div className="set-list">
            {rows.filter((r) => r.section === "xMonitor").map((r) => <SettingRow key={r.display} row={r} />)}
          </div>
        </div>
      ))}
      {sec("browser", (
        <>
          <div data-anchor="startup"><StartupBrowser engine={engine} part="advanced" /></div>
          <Connections engine={engine} part="feed" />
          <div data-anchor="recording"><Recording /></div>
        </>
      ))}
      {sec("lab", <div data-anchor="lab"><LabSettings engine={engine} /></div>)}
    </div>
  );
}
