import { useEffect, useState } from "react";
import { api, isTauri } from "../source";
import type { MemView } from "../memoryTypes";

/** Extended hours (pre-market and after hours) paper trading for SPY and QQQ (Settings, Stocks). Saved with the stocks-config command. */
export function ExtendedHoursSettings() {
  const [v, setV] = useState<MemView | null>(null);
  const [msg, setMsg] = useState("");
  const load = () => api.learning("stocks-memory-view").then((t) => setV(JSON.parse(t) as MemView)).catch(() => {});
  useEffect(() => { if (isTauri()) void load(); }, []);
  const send = async (patch: object) => {
    try {
      setMsg(await api.learning(`stocks-config:${JSON.stringify({ extendedHours: patch })}`));
      await load();
    } catch (e) {
      setMsg(e instanceof Error ? e.message : String(e));
    }
  };
  const x = v?.settings.extendedHours;
  const sw = (label: string, on: boolean, f: (b: boolean) => object) => (
    <label className="switch"><input type="checkbox" role="switch" aria-label={label} checked={on} onChange={(e) => void send(f(e.target.checked))} /><span className="track" aria-hidden="true" /></label>
  );
  const num = (label: string, value: number, key: string, width = 80) => (
    <input aria-label={label} style={{ width }} defaultValue={value} key={`${key}${value}`} onBlur={(e) => { const n = Number(e.target.value); if (Number.isFinite(n)) void send({ [key]: n }); }} />
  );
  return (
    <div className="field" data-anchor="extended-hours" style={{ marginTop: 14 }}>
      <div className="lblrow"><b>Extended hours (pre-market and after hours)</b></div>
      <div className="s-item">
        <div className="s-head"><span className="s-label">Trade extended hours</span><span className="s-ctl">{sw("Extended hours", x?.enabled ?? true, (b) => ({ enabled: b }))}</span></div>
        <div className="s-help">Pretend money only. SPY and QQQ can trade from 4:00 to 9:30 am and from 4:00 to 8:00 pm New York time (1:00 to 5:00 pm on early close days). Half size, tight spreads only, and every order is a limit order that must be marketable on a fresh quote. The free feed is thin out there, so many setups will simply not fill.</div>
      </div>
      <div className="s-item">
        <div className="s-head"><span className="s-label">Pre-market (4:00 to 9:30 am)</span><span className="s-ctl">{sw("Pre-market", x?.pre ?? true, (b) => ({ pre: b }))}</span></div>
      </div>
      <div className="s-item">
        <div className="s-head"><span className="s-label">After hours (4:00 to 8:00 pm)</span><span className="s-ctl">{sw("After hours", x?.post ?? true, (b) => ({ post: b }))}</span></div>
      </div>
      <div className="s-item">
        <div className="s-head"><span className="s-label">Size against the regular session</span><span className="s-ctl">{num("Extended hours size", x?.sizeMult ?? 0.5, "sizeMult")}</span></div>
        <div className="s-help">0.1 to 1. At 0.5 a position is half of what the regular session would take.</div>
      </div>
      <div className="s-item">
        <div className="s-head"><span className="s-label">Widest spread allowed (percent)</span><span className="s-ctl">{num("Extended hours spread limit", x?.maxSpreadPct ?? 0.05, "maxSpreadPct")}</span></div>
        <div className="s-help">0.05 means 0.05 percent of the price. New entries are blocked when the spread is wider.</div>
      </div>
      <div className="s-item">
        <div className="s-head"><span className="s-label">No quote for this many seconds means no trade</span><span className="s-ctl">{num("Extended hours quote age", x?.quoteStaleSecs ?? 30, "quoteStaleSecs")}</span></div>
      </div>
      <div className="s-item">
        <div className="s-head"><span className="s-label">Hold into after hours</span><span className="s-ctl">{sw("Hold into after hours", x?.holdIntoAfterHours ?? false, (b) => ({ holdIntoAfterHours: b }))}</span></div>
        <div className="s-help">Off: day positions from the regular session close before 4:00 pm. On: they may stay open until 7:55 pm. Nothing is ever held overnight except the daily swing strategy.</div>
      </div>
      <div className="s-item">
        <div className="s-head"><span className="s-label">Pre-market positions carry into the open</span><span className="s-ctl">{sw("Convert pre-market positions", x?.convertPreToRegular ?? false, (b) => ({ convertPreToRegular: b }))}</span></div>
        <div className="s-help">Off: pre-market positions close before 9:30 am. On: they become regular session positions and follow the usual 3:55 pm rule.</div>
      </div>
      {msg && <div className="note" role="status">{msg}</div>}
    </div>
  );
}
